use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use super::weights::{ConvLayerWeights, Rife46Weights};
use super::{BLOCK_SPECS, RIFE46_SHADER_SRC};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DownsampleParams {
    in_w: u32,
    in_h: u32,
    out_w: u32,
    out_h: u32,
    scale: f32,
    timestep: f32,
    has_flow: u32,
    _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ConvParams {
    in_c: u32,
    in_c_pairs: u32,
    out_c: u32,
    in_w: u32,
    in_h: u32,
    out_w: u32,
    out_h: u32,
    stride: u32,
    has_res: u32,
    _p0: u32,
    _p1: u32,
    _p2: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LastConvParams {
    in_c: u32,
    in_c_pairs: u32,
    fw: u32,
    fh: u32,
    out_w: u32,
    out_h: u32,
    _p0: u32,
    _p1: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct UpsampleParams {
    in_w: u32,
    in_h: u32,
    out_w: u32,
    out_h: u32,
    scale: f32,
    accum: u32,
    _p0: u32,
    _p1: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct WarpParams {
    w: u32,
    h: u32,
    _p0: u32,
    _p1: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ExtractParams {
    pw: u32,
    ph: u32,
    w: u32,
    h: u32,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct ConvGpu {
    in_c: u32,
    in_c_pairs: u32,
    out_c: u32,
    weights: wgpu::Buffer,
    bias: wgpu::Buffer,
}

impl Drop for ConvGpu {
    fn drop(&mut self) {
        self.weights.destroy();
        self.bias.destroy();
    }
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct LastConvGpu {
    in_c: u32,
    in_c_pairs: u32,
    weights: wgpu::Buffer,
    bias: wgpu::Buffer,
}

impl Drop for LastConvGpu {
    fn drop(&mut self) {
        self.weights.destroy();
        self.bias.destroy();
    }
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct BlockGpu {
    scale: f32,
    conv0_0: ConvGpu,
    conv0_1: ConvGpu,
    res: Vec<ConvGpu>,
    lastconv: LastConvGpu,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct ScratchBuffers {
    pw: u32,
    ph: u32,
    img0: wgpu::Buffer,
    img1: wgpu::Buffer,
    w0: wgpu::Buffer,
    w1: wgpu::Buffer,
    flow: wgpu::Buffer,
    mask: wgpu::Buffer,
    x_in: wgpu::Buffer,
    conv0_0_out: wgpu::Buffer,
    feat_a: wgpu::Buffer,
    feat_b: wgpu::Buffer,
    ps_out: wgpu::Buffer,
    extract_gpu: wgpu::Buffer,
    extract_readback: wgpu::Buffer,
}

impl Drop for ScratchBuffers {
    fn drop(&mut self) {
        self.img0.destroy();
        self.img1.destroy();
        self.w0.destroy();
        self.w1.destroy();
        self.flow.destroy();
        self.mask.destroy();
        self.x_in.destroy();
        self.conv0_0_out.destroy();
        self.feat_a.destroy();
        self.feat_b.destroy();
        self.ps_out.destroy();
        self.extract_gpu.destroy();
        self.extract_readback.destroy();
    }
}

pub struct Rife46Output {
    pub width: u32,
    pub height: u32,
    pub flow: Vec<[f32; 4]>,
    pub mask: Vec<f32>,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub struct Rife46Gpu {
    ds_pipeline: wgpu::ComputePipeline,
    ds_bgl: wgpu::BindGroupLayout,
    conv_pipeline: wgpu::ComputePipeline,
    conv_bgl: wgpu::BindGroupLayout,
    lc_pipeline: wgpu::ComputePipeline,
    lc_bgl: wgpu::BindGroupLayout,
    up_pipeline: wgpu::ComputePipeline,
    up_bgl: wgpu::BindGroupLayout,
    warp_pipeline: wgpu::ComputePipeline,
    warp_bgl: wgpu::BindGroupLayout,
    ex_pipeline: wgpu::ComputePipeline,
    ex_bgl: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    uniform_stride: u32,
    blocks: Vec<BlockGpu>,
    scratch: Option<ScratchBuffers>,
}

impl Drop for Rife46Gpu {
    fn drop(&mut self) {
        self.uniform_buf.destroy();
    }
}

const MAX_UNIFORM_SLOTS: usize = 64;

fn storage_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn uniform_entry(binding: u32, min_size: u64) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: wgpu::BufferSize::new(min_size),
        },
        count: None,
    }
}

fn make_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    entry_point: &str,
    entries: &[wgpu::BindGroupLayoutEntry],
) -> (wgpu::ComputePipeline, wgpu::BindGroupLayout) {
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(entry_point),
        entries,
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(entry_point),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(entry_point),
        layout: Some(&pl),
        module,
        entry_point: Some(entry_point),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    (pipeline, bgl)
}

fn upload_conv(device: &wgpu::Device, l: &ConvLayerWeights, label: &str) -> ConvGpu {
    let weights = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::cast_slice(&l.weights_f16_packed),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let bias = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::cast_slice(&l.bias_and_beta),
        usage: wgpu::BufferUsages::STORAGE,
    });
    ConvGpu {
        in_c: l.in_c as u32,
        in_c_pairs: l.in_c.div_ceil(2) as u32,
        out_c: l.out_c as u32,
        weights,
        bias,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn storage_buf(device: &wgpu::Device, floats: usize, extra: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("rife46_scratch"),
        size: (floats.max(1) * 4) as u64,
        usage: wgpu::BufferUsages::STORAGE | extra,
        mapped_at_creation: false,
    })
}

#[cfg(any(not(target_arch = "wasm32"), test))]
fn validate_infer_inputs(
    width: u32,
    height: u32,
    img0_len: usize,
    img1_len: usize,
) -> Result<(usize, usize), String> {
    if width == 0 || height == 0 {
        return Err(format!(
            "RIFE input dimensions must be non-zero, got {width}x{height}"
        ));
    }
    let w = width as usize;
    let h = height as usize;
    let expected = w
        .checked_mul(h)
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or_else(|| format!("RIFE input dimensions overflow: {width}x{height}"))?;
    if img0_len != expected || img1_len != expected {
        return Err("RIFE input image size mismatch".into());
    }
    Ok((w, h))
}

impl Rife46Gpu {
    pub fn new(device: &wgpu::Device, weights: &Rife46Weights) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rife46"),
            source: wgpu::ShaderSource::Wgsl(RIFE46_SHADER_SRC.into()),
        });

        let (ds_pipeline, ds_bgl) = make_pipeline(
            device,
            &module,
            "downsample_concat",
            &[
                uniform_entry(0, std::mem::size_of::<DownsampleParams>() as u64),
                storage_entry(1, true),
                storage_entry(2, true),
                storage_entry(3, true),
                storage_entry(4, true),
                storage_entry(5, false),
            ],
        );
        let (conv_pipeline, conv_bgl) = make_pipeline(
            device,
            &module,
            "conv2d_3x3",
            &[
                uniform_entry(0, std::mem::size_of::<ConvParams>() as u64),
                storage_entry(1, true),
                storage_entry(2, true),
                storage_entry(3, true),
                storage_entry(4, false),
            ],
        );
        let (lc_pipeline, lc_bgl) = make_pipeline(
            device,
            &module,
            "conv_transpose_ps",
            &[
                uniform_entry(0, std::mem::size_of::<LastConvParams>() as u64),
                storage_entry(1, true),
                storage_entry(2, true),
                storage_entry(3, true),
                storage_entry(4, false),
            ],
        );
        let (up_pipeline, up_bgl) = make_pipeline(
            device,
            &module,
            "upsample_accum",
            &[
                uniform_entry(0, std::mem::size_of::<UpsampleParams>() as u64),
                storage_entry(1, true),
                storage_entry(2, false),
                storage_entry(3, false),
            ],
        );
        let (warp_pipeline, warp_bgl) = make_pipeline(
            device,
            &module,
            "warp_bilinear",
            &[
                uniform_entry(0, std::mem::size_of::<WarpParams>() as u64),
                storage_entry(1, true),
                storage_entry(2, true),
                storage_entry(3, true),
                storage_entry(4, false),
                storage_entry(5, false),
            ],
        );
        let (ex_pipeline, ex_bgl) = make_pipeline(
            device,
            &module,
            "extract_output",
            &[
                uniform_entry(0, std::mem::size_of::<ExtractParams>() as u64),
                storage_entry(1, true),
                storage_entry(2, true),
                storage_entry(3, false),
            ],
        );

        let uniform_stride = crate::interface_scale::aligned_uniform_stride(
            256,
            device.limits().min_uniform_buffer_offset_alignment,
        );
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rife46_uniforms"),
            size: u64::from(uniform_stride) * MAX_UNIFORM_SLOTS as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let blocks = weights
            .blocks
            .iter()
            .enumerate()
            .map(|(bi, b)| {
                let (_, _, scale) = BLOCK_SPECS[bi];
                let conv0_0 = upload_conv(device, &b.conv0_0, "rife_conv0_0");
                let conv0_1 = upload_conv(device, &b.conv0_1, "rife_conv0_1");
                let res = b
                    .res
                    .iter()
                    .map(|r| upload_conv(device, r, "rife_res"))
                    .collect();
                let lastconv = LastConvGpu {
                    in_c: b.lastconv.in_c as u32,
                    in_c_pairs: (b.lastconv.in_c / 2) as u32,
                    weights: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("rife_lastconv_w"),
                        contents: bytemuck::cast_slice(&b.lastconv.weights_f16_packed),
                        usage: wgpu::BufferUsages::STORAGE,
                    }),
                    bias: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("rife_lastconv_b"),
                        contents: bytemuck::cast_slice(&b.lastconv.bias),
                        usage: wgpu::BufferUsages::STORAGE,
                    }),
                };
                BlockGpu {
                    scale,
                    conv0_0,
                    conv0_1,
                    res,
                    lastconv,
                }
            })
            .collect();

        Self {
            ds_pipeline,
            ds_bgl,
            conv_pipeline,
            conv_bgl,
            lc_pipeline,
            lc_bgl,
            up_pipeline,
            up_bgl,
            warp_pipeline,
            warp_bgl,
            ex_pipeline,
            ex_bgl,
            uniform_buf,
            uniform_stride,
            blocks,
            scratch: None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn ensure_scratch(&mut self, device: &wgpu::Device, pw: u32, ph: u32) {
        let current = self.scratch.as_ref().map(|s| (s.pw, s.ph));
        let Some((pw, ph)) = next_scratch_dims(current, pw, ph) else {
            return;
        };
        let phw = (pw as usize) * (ph as usize);
        let extract_floats = 5 * phw;
        self.scratch = Some(ScratchBuffers {
            pw,
            ph,
            img0: storage_buf(device, 3 * phw, wgpu::BufferUsages::COPY_DST),
            img1: storage_buf(device, 3 * phw, wgpu::BufferUsages::COPY_DST),
            w0: storage_buf(device, 3 * phw, wgpu::BufferUsages::empty()),
            w1: storage_buf(device, 3 * phw, wgpu::BufferUsages::empty()),
            flow: storage_buf(device, 4 * phw, wgpu::BufferUsages::empty()),
            mask: storage_buf(device, phw, wgpu::BufferUsages::empty()),
            x_in: storage_buf(device, 12 * phw, wgpu::BufferUsages::empty()),
            conv0_0_out: storage_buf(device, 8 * phw, wgpu::BufferUsages::empty()),
            feat_a: storage_buf(device, 4 * phw, wgpu::BufferUsages::empty()),
            feat_b: storage_buf(device, 4 * phw, wgpu::BufferUsages::empty()),
            ps_out: storage_buf(device, 5 * phw, wgpu::BufferUsages::empty()),
            extract_gpu: storage_buf(device, extract_floats, wgpu::BufferUsages::COPY_SRC),
            extract_readback: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("rife46_readback"),
                size: (extract_floats * 4) as u64,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        });
    }

    /// Runs RIFE v4.6 inference at `t = 0.5` on two RGB images (`height * width * 3` f32 in
    /// `0..=1`, row-major interleaved RGB).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn infer(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        img0_rgb: &[f32],
        img1_rgb: &[f32],
        width: u32,
        height: u32,
    ) -> Result<Rife46Output, String> {
        let (w, h) = validate_infer_inputs(width, height, img0_rgb.len(), img1_rgb.len())?;
        let pw = width.div_ceil(32) * 32;
        let ph = height.div_ceil(32) * 32;
        self.ensure_scratch(device, pw, ph);

        let pad_chw = |rgb: &[f32]| -> Vec<f32> {
            let pwu = pw as usize;
            let phu = ph as usize;
            let phw = pwu * phu;
            let mut out = vec![0.0f32; 3 * phw];
            for y in 0..phu {
                let sy = y.min(h - 1);
                for x in 0..pwu {
                    let sx = x.min(w - 1);
                    let src = (sy * w + sx) * 3;
                    let dst = y * pwu + x;
                    out[dst] = rgb[src].clamp(0.0, 1.0);
                    out[phw + dst] = rgb[src + 1].clamp(0.0, 1.0);
                    out[2 * phw + dst] = rgb[src + 2].clamp(0.0, 1.0);
                }
            }
            out
        };

        let s = self.scratch.as_ref().unwrap();
        queue.write_buffer(&s.img0, 0, bytemuck::cast_slice(&pad_chw(img0_rgb)));
        queue.write_buffer(&s.img1, 0, bytemuck::cast_slice(&pad_chw(img1_rgb)));

        let stride = self.uniform_stride as usize;
        let mut uniform_stage = vec![0u8; MAX_UNIFORM_SLOTS * stride];
        let mut next_slot = 0u32;
        let mut push_uniform = |bytes: &[u8]| -> u32 {
            let off = (next_slot as usize) * stride;
            uniform_stage[off..off + bytes.len()].copy_from_slice(bytes);
            let slot_off = next_slot * self.uniform_stride;
            next_slot += 1;
            slot_off
        };

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("rife46_infer"),
        });

        let mut pass_ops: Vec<PassOp> = Vec::with_capacity(60);

        for (bi, block) in self.blocks.iter().enumerate() {
            let sc = block.scale as u32;
            let ih = ph / sc;
            let iw = pw / sc;
            let h2 = ih / 2;
            let w2 = iw / 2;
            let fh = ih / 4;
            let fw = iw / 4;

            let ds_off = push_uniform(bytemuck::bytes_of(&DownsampleParams {
                in_w: pw,
                in_h: ph,
                out_w: iw,
                out_h: ih,
                scale: block.scale,
                timestep: 0.5,
                has_flow: u32::from(bi > 0),
                _pad: 0,
            }));
            pass_ops.push(PassOp::Downsample {
                bi,
                off: ds_off,
                w: iw,
                h: ih,
            });

            let c0_off = push_uniform(bytemuck::bytes_of(&ConvParams {
                in_c: block.conv0_0.in_c,
                in_c_pairs: block.conv0_0.in_c_pairs,
                out_c: block.conv0_0.out_c,
                in_w: iw,
                in_h: ih,
                out_w: w2,
                out_h: h2,
                stride: 2,
                has_res: 0,
                _p0: 0,
                _p1: 0,
                _p2: 0,
            }));
            pass_ops.push(PassOp::Conv {
                bi,
                kind: ConvKind::Conv0_0,
                off: c0_off,
                w: w2,
                h: h2,
                oc: block.conv0_0.out_c,
            });

            let c1_off = push_uniform(bytemuck::bytes_of(&ConvParams {
                in_c: block.conv0_1.in_c,
                in_c_pairs: block.conv0_1.in_c_pairs,
                out_c: block.conv0_1.out_c,
                in_w: w2,
                in_h: h2,
                out_w: fw,
                out_h: fh,
                stride: 2,
                has_res: 0,
                _p0: 0,
                _p1: 0,
                _p2: 0,
            }));
            pass_ops.push(PassOp::Conv {
                bi,
                kind: ConvKind::Conv0_1,
                off: c1_off,
                w: fw,
                h: fh,
                oc: block.conv0_1.out_c,
            });

            for (ri, r) in block.res.iter().enumerate() {
                let r_off = push_uniform(bytemuck::bytes_of(&ConvParams {
                    in_c: r.in_c,
                    in_c_pairs: r.in_c_pairs,
                    out_c: r.out_c,
                    in_w: fw,
                    in_h: fh,
                    out_w: fw,
                    out_h: fh,
                    stride: 1,
                    has_res: 1,
                    _p0: 0,
                    _p1: 0,
                    _p2: 0,
                }));
                pass_ops.push(PassOp::Conv {
                    bi,
                    kind: ConvKind::Res(ri),
                    off: r_off,
                    w: fw,
                    h: fh,
                    oc: r.out_c,
                });
            }

            let lc_off = push_uniform(bytemuck::bytes_of(&LastConvParams {
                in_c: block.lastconv.in_c,
                in_c_pairs: block.lastconv.in_c_pairs,
                fw,
                fh,
                out_w: iw,
                out_h: ih,
                _p0: 0,
                _p1: 0,
            }));
            pass_ops.push(PassOp::LastConv {
                bi,
                off: lc_off,
                w: iw,
                h: ih,
            });

            let up_off = push_uniform(bytemuck::bytes_of(&UpsampleParams {
                in_w: iw,
                in_h: ih,
                out_w: pw,
                out_h: ph,
                scale: block.scale,
                accum: u32::from(bi > 0),
                _p0: 0,
                _p1: 0,
            }));
            pass_ops.push(PassOp::Upsample {
                off: up_off,
                w: pw,
                h: ph,
            });

            if bi < 3 {
                let wp_off = push_uniform(bytemuck::bytes_of(&WarpParams {
                    w: pw,
                    h: ph,
                    _p0: 0,
                    _p1: 0,
                }));
                pass_ops.push(PassOp::Warp {
                    off: wp_off,
                    w: pw,
                    h: ph,
                });
            }
        }

        let ex_off = push_uniform(bytemuck::bytes_of(&ExtractParams {
            pw,
            ph,
            w: width,
            h: height,
        }));
        pass_ops.push(PassOp::Extract {
            off: ex_off,
            w: width,
            h: height,
        });

        queue.write_buffer(
            &self.uniform_buf,
            0,
            &uniform_stage[..(next_slot as usize) * stride],
        );

        let ub_binding = |size: usize| {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &self.uniform_buf,
                offset: 0,
                size: wgpu::BufferSize::new(size as u64),
            })
        };

        let ds_bg0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rife_ds0"),
            layout: &self.ds_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ub_binding(std::mem::size_of::<DownsampleParams>()),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: s.img0.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: s.img1.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: s.flow.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: s.mask.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: s.x_in.as_entire_binding(),
                },
            ],
        });
        let ds_bgw = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rife_dsw"),
            layout: &self.ds_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ub_binding(std::mem::size_of::<DownsampleParams>()),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: s.w0.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: s.w1.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: s.flow.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: s.mask.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: s.x_in.as_entire_binding(),
                },
            ],
        });
        let up_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rife_up"),
            layout: &self.up_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ub_binding(std::mem::size_of::<UpsampleParams>()),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: s.ps_out.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: s.flow.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: s.mask.as_entire_binding(),
                },
            ],
        });
        let warp_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rife_warp"),
            layout: &self.warp_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ub_binding(std::mem::size_of::<WarpParams>()),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: s.img0.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: s.img1.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: s.flow.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: s.w0.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: s.w1.as_entire_binding(),
                },
            ],
        });
        let ex_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rife_ex"),
            layout: &self.ex_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ub_binding(std::mem::size_of::<ExtractParams>()),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: s.flow.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: s.mask.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: s.extract_gpu.as_entire_binding(),
                },
            ],
        });

        let make_conv_bg = |src: &wgpu::Buffer, layer: &ConvGpu, dst: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("rife_conv"),
                layout: &self.conv_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: ub_binding(std::mem::size_of::<ConvParams>()),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: src.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: layer.weights.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: layer.bias.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: dst.as_entire_binding(),
                    },
                ],
            })
        };

        let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("rife46_pass"),
            timestamp_writes: None,
        });
        for op in pass_ops {
            match op {
                PassOp::Downsample { bi, off, w, h } => {
                    cpass.set_pipeline(&self.ds_pipeline);
                    cpass.set_bind_group(0, if bi == 0 { &ds_bg0 } else { &ds_bgw }, &[off]);
                    cpass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
                }
                PassOp::Conv {
                    bi,
                    kind,
                    off,
                    w,
                    h,
                    oc,
                } => {
                    let b = &self.blocks[bi];
                    let bg = match kind {
                        ConvKind::Conv0_0 => make_conv_bg(&s.x_in, &b.conv0_0, &s.conv0_0_out),
                        ConvKind::Conv0_1 => make_conv_bg(&s.conv0_0_out, &b.conv0_1, &s.feat_a),
                        ConvKind::Res(ri) => {
                            if ri % 2 == 0 {
                                make_conv_bg(&s.feat_a, &b.res[ri], &s.feat_b)
                            } else {
                                make_conv_bg(&s.feat_b, &b.res[ri], &s.feat_a)
                            }
                        }
                    };
                    cpass.set_pipeline(&self.conv_pipeline);
                    cpass.set_bind_group(0, &bg, &[off]);
                    cpass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), oc);
                }
                PassOp::LastConv { bi, off, w, h } => {
                    let lc = &self.blocks[bi].lastconv;
                    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("rife_lc"),
                        layout: &self.lc_bgl,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: ub_binding(std::mem::size_of::<LastConvParams>()),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: s.feat_a.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: lc.weights.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: lc.bias.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 4,
                                resource: s.ps_out.as_entire_binding(),
                            },
                        ],
                    });
                    cpass.set_pipeline(&self.lc_pipeline);
                    cpass.set_bind_group(0, &bg, &[off]);
                    cpass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 5);
                }
                PassOp::Upsample { off, w, h } => {
                    cpass.set_pipeline(&self.up_pipeline);
                    cpass.set_bind_group(0, &up_bg, &[off]);
                    cpass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
                }
                PassOp::Warp { off, w, h } => {
                    cpass.set_pipeline(&self.warp_pipeline);
                    cpass.set_bind_group(0, &warp_bg, &[off]);
                    cpass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
                }
                PassOp::Extract { off, w, h } => {
                    cpass.set_pipeline(&self.ex_pipeline);
                    cpass.set_bind_group(0, &ex_bg, &[off]);
                    cpass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
                }
            }
        }
        drop(cpass);

        let out_bytes = (w * h * 5 * 4) as u64;
        encoder.copy_buffer_to_buffer(&s.extract_gpu, 0, &s.extract_readback, 0, out_bytes);
        queue.submit(std::iter::once(encoder.finish()));

        let slice = s.extract_readback.slice(0..out_bytes);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv()
            .map_err(|_| "RIFE readback channel closed")?
            .map_err(|e| format!("RIFE readback map failed: {e:?}"))?;

        let mapped = slice
            .get_mapped_range()
            .map_err(|e| format!("RIFE get_mapped_range failed: {e:?}"))?;
        let floats: &[f32] = bytemuck::cast_slice(&mapped);
        let mut flow = Vec::with_capacity(w * h);
        let mut mask = Vec::with_capacity(w * h);
        for pix in floats.as_chunks::<5>().0 {
            flow.push([pix[0], pix[1], pix[2], pix[3]]);
            mask.push(pix[4]);
        }
        drop(mapped);
        s.extract_readback.unmap();

        Ok(Rife46Output {
            width,
            height,
            flow,
            mask,
        })
    }
}

#[cfg(any(not(target_arch = "wasm32"), test))]
fn next_scratch_dims(current: Option<(u32, u32)>, pw: u32, ph: u32) -> Option<(u32, u32)> {
    match current {
        Some((cw, ch)) if cw >= pw && ch >= ph => None,
        Some((cw, ch)) => Some((pw.max(cw), ph.max(ch))),
        None => Some((pw, ph)),
    }
}

#[cfg(not(target_arch = "wasm32"))]
enum ConvKind {
    Conv0_0,
    Conv0_1,
    Res(usize),
}

#[cfg(not(target_arch = "wasm32"))]
enum PassOp {
    Downsample {
        bi: usize,
        off: u32,
        w: u32,
        h: u32,
    },
    Conv {
        bi: usize,
        kind: ConvKind,
        off: u32,
        w: u32,
        h: u32,
        oc: u32,
    },
    LastConv {
        bi: usize,
        off: u32,
        w: u32,
        h: u32,
    },
    Upsample {
        off: u32,
        w: u32,
        h: u32,
    },
    Warp {
        off: u32,
        w: u32,
        h: u32,
    },
    Extract {
        off: u32,
        w: u32,
        h: u32,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_dims_grow_monotonically() {
        assert_eq!(next_scratch_dims(None, 384, 544), Some((384, 544)));
        assert_eq!(next_scratch_dims(Some((384, 544)), 384, 544), None);
        assert_eq!(next_scratch_dims(Some((384, 544)), 256, 320), None);
        assert_eq!(
            next_scratch_dims(Some((384, 544)), 512, 320),
            Some((512, 544))
        );
        assert_eq!(next_scratch_dims(Some((512, 544)), 384, 544), None);
        assert_eq!(next_scratch_dims(Some((512, 544)), 512, 320), None);
        assert_eq!(
            next_scratch_dims(Some((512, 544)), 320, 640),
            Some((512, 640))
        );
    }

    #[test]
    fn validate_infer_inputs_rejects_zero_dimensions_and_mismatches() {
        assert!(validate_infer_inputs(0, 0, 0, 0).is_err());
        assert!(validate_infer_inputs(0, 32, 0, 0).is_err());
        assert!(validate_infer_inputs(32, 0, 0, 0).is_err());
        assert!(validate_infer_inputs(4, 4, 47, 48).is_err());
        assert!(validate_infer_inputs(4, 4, 48, 49).is_err());
        assert_eq!(validate_infer_inputs(4, 4, 48, 48), Ok((4, 4)));
    }

    #[test]
    fn rife46_wgsl_parses_cleanly() {
        let parsed = naga::front::wgsl::parse_str(RIFE46_SHADER_SRC);
        assert!(
            parsed.is_ok(),
            "rife46.wgsl parse failed: {:?}",
            parsed.err()
        );
    }
}
