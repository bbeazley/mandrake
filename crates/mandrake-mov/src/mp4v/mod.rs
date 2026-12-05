mod headers;
mod idct;
mod mc;
mod tables;
mod yuv;

use crate::MovError;
use crate::bits::BitReader;
use crate::container::VideoTrackInfo;

use headers::{
    VOP_START_CODE, VolHeader, VopCodingType, VopHeader, find_start_code, parse_vol,
    parse_vol_from_bytes, parse_vop_header, try_parse_video_packet_header,
};
use idct::{idct_add, idct_put};
use mc::{chroma_mv_1mv, chroma_mv_4mv, copy_block, mc_block};
use tables::{
    ALT_HORIZONTAL_SCAN, ALT_VERTICAL_SCAN, DQUANT_TABLE, INTRA_DC_VLC_THR, MbType, ZIGZAG_SCAN,
    dc_scaler, decode_cbpy, decode_dc_diff, decode_dc_size_chroma, decode_dc_size_luma,
    decode_mcbpc_inter, decode_mcbpc_intra, decode_mvd, decode_tcoef,
};
use yuv::yuv420p_to_rgba;

pub struct VideoDecoder {
    vol: Option<VolHeader>,
    width: usize,
    height: usize,
    mb_width: usize,
    mb_height: usize,
    y_stride: usize,
    c_stride: usize,

    ref_y: Vec<u8>,
    ref_cb: Vec<u8>,
    ref_cr: Vec<u8>,
    cur_y: Vec<u8>,
    cur_cb: Vec<u8>,
    cur_cr: Vec<u8>,

    mb_is_intra: Vec<bool>,
    mb_quant: Vec<u8>,
    mb_slice: Vec<u32>,
    mb_mvs: Vec<[(i16, i16); 4]>,

    luma_dc: Vec<i16>,
    luma_ac_top: Vec<[i16; 7]>,
    luma_ac_left: Vec<[i16; 7]>,
    cb_dc: Vec<i16>,
    cb_ac_top: Vec<[i16; 7]>,
    cb_ac_left: Vec<[i16; 7]>,
    cr_dc: Vec<i16>,
    cr_ac_top: Vec<[i16; 7]>,
    cr_ac_left: Vec<[i16; 7]>,
}

pub(crate) fn vol_dimensions(esds_config: &[u8]) -> Result<Option<(u32, u32)>, MovError> {
    if esds_config.is_empty() {
        return Ok(None);
    }
    Ok(parse_vol_from_bytes(esds_config)?.map(|v| (v.width, v.height)))
}

impl VideoDecoder {
    fn validate_and_parse(
        track: &VideoTrackInfo,
    ) -> Result<(Option<VolHeader>, usize, usize), MovError> {
        if track.codec != *b"mp4v" {
            return Err(MovError::Unsupported("video codec is not mp4v"));
        }

        let vol = if !track.esds_config.is_empty() {
            parse_vol_from_bytes(&track.esds_config)?
        } else {
            None
        };

        let (width, height) = match &vol {
            Some(v) => (v.width as usize, v.height as usize),
            None => (track.width as usize, track.height as usize),
        };
        if width == 0 || height == 0 || width > 8192 || height > 8192 {
            return Err(MovError::Corrupt("invalid video dimensions"));
        }

        Ok((vol, width, height))
    }

    pub fn validate(track: &VideoTrackInfo) -> Result<(), MovError> {
        Self::validate_and_parse(track)?;
        Ok(())
    }

    pub fn new(track: &VideoTrackInfo) -> Result<Self, MovError> {
        let (vol, width, height) = Self::validate_and_parse(track)?;

        let mut dec = Self {
            vol,
            width: 0,
            height: 0,
            mb_width: 0,
            mb_height: 0,
            y_stride: 0,
            c_stride: 0,
            ref_y: Vec::new(),
            ref_cb: Vec::new(),
            ref_cr: Vec::new(),
            cur_y: Vec::new(),
            cur_cb: Vec::new(),
            cur_cr: Vec::new(),
            mb_is_intra: Vec::new(),
            mb_quant: Vec::new(),
            mb_slice: Vec::new(),
            mb_mvs: Vec::new(),
            luma_dc: Vec::new(),
            luma_ac_top: Vec::new(),
            luma_ac_left: Vec::new(),
            cb_dc: Vec::new(),
            cb_ac_top: Vec::new(),
            cb_ac_left: Vec::new(),
            cr_dc: Vec::new(),
            cr_ac_top: Vec::new(),
            cr_ac_left: Vec::new(),
        };
        dec.allocate_buffers(width, height);
        Ok(dec)
    }

    fn allocate_buffers(&mut self, width: usize, height: usize) {
        if self.width == width && self.height == height && !self.ref_y.is_empty() {
            return;
        }
        let mb_width = width.div_ceil(16);
        let mb_height = height.div_ceil(16);
        let y_stride = mb_width * 16;
        let y_height = mb_height * 16;
        let c_stride = mb_width * 8;
        let c_height = mb_height * 8;
        let mb_count = mb_width * mb_height;
        let luma_blocks = mb_count * 4;

        self.width = width;
        self.height = height;
        self.mb_width = mb_width;
        self.mb_height = mb_height;
        self.y_stride = y_stride;
        self.c_stride = c_stride;

        self.ref_y = vec![16; y_stride * y_height];
        self.ref_cb = vec![128; c_stride * c_height];
        self.ref_cr = vec![128; c_stride * c_height];
        self.cur_y = vec![16; y_stride * y_height];
        self.cur_cb = vec![128; c_stride * c_height];
        self.cur_cr = vec![128; c_stride * c_height];

        self.mb_is_intra = vec![false; mb_count];
        self.mb_quant = vec![1; mb_count];
        self.mb_slice = vec![0; mb_count];
        self.mb_mvs = vec![[(0, 0); 4]; mb_count];

        self.luma_dc = vec![1024; luma_blocks];
        self.luma_ac_top = vec![[0; 7]; luma_blocks];
        self.luma_ac_left = vec![[0; 7]; luma_blocks];
        self.cb_dc = vec![1024; mb_count];
        self.cb_ac_top = vec![[0; 7]; mb_count];
        self.cb_ac_left = vec![[0; 7]; mb_count];
        self.cr_dc = vec![1024; mb_count];
        self.cr_ac_top = vec![[0; 7]; mb_count];
        self.cr_ac_left = vec![[0; 7]; mb_count];
    }

    pub fn yuv_planes(&self) -> (&[u8], &[u8], &[u8], usize, usize) {
        (
            &self.ref_y,
            &self.ref_cb,
            &self.ref_cr,
            self.y_stride,
            self.c_stride,
        )
    }

    pub fn decode_frame(&mut self, sample: &[u8], out_rgba: &mut Vec<u8>) -> Result<(), MovError> {
        let mut pos = 0usize;
        let mut decoded_vop = false;

        while let Some((sc_pos, code)) = find_start_code(sample, pos) {
            let payload_start = sc_pos + 4;
            if (0x20..=0x2F).contains(&code) {
                let mut reader = BitReader::new(&sample[payload_start..]);
                let vol = parse_vol(&mut reader)?;
                let vol_w = vol.width as usize;
                let vol_h = vol.height as usize;
                if vol_w == 0 || vol_h == 0 || vol_w > 8192 || vol_h > 8192 {
                    return Err(MovError::Corrupt("invalid VOL dimensions"));
                }
                if vol_w != self.width || vol_h != self.height {
                    return Err(MovError::Unsupported("mid-stream VOL dimension change"));
                }
                self.vol = Some(vol);
                pos = payload_start;
                continue;
            }
            if code == VOP_START_CODE {
                let vol = self
                    .vol
                    .clone()
                    .ok_or(MovError::Corrupt("VOP encountered before VOL header"))?;
                let mut reader = BitReader::new(&sample[payload_start..]);
                let vop = parse_vop_header(&mut reader, &vol)?;
                if vop.coded {
                    self.decode_vop(&mut reader, &vol, vop)?;
                    std::mem::swap(&mut self.ref_y, &mut self.cur_y);
                    std::mem::swap(&mut self.ref_cb, &mut self.cur_cb);
                    std::mem::swap(&mut self.ref_cr, &mut self.cur_cr);
                }
                decoded_vop = true;
                break;
            }
            pos = sc_pos + 3;
        }

        if !decoded_vop {
            return Err(MovError::Corrupt("video sample missing VOP start code"));
        }

        yuv420p_to_rgba(
            &self.ref_y,
            &self.ref_cb,
            &self.ref_cr,
            self.y_stride,
            self.c_stride,
            self.width,
            self.height,
            out_rgba,
        );
        Ok(())
    }

    fn decode_vop(
        &mut self,
        reader: &mut BitReader<'_>,
        vol: &VolHeader,
        mut vop: VopHeader,
    ) -> Result<(), MovError> {
        let mb_count = self.mb_width * self.mb_height;
        self.mb_slice.fill(0);
        let mut slice_id = 1u32;
        let mut quant = vop.quant;
        let mut mb_idx = 0usize;

        while mb_idx < mb_count {
            if !vol.resync_marker_disable
                && mb_idx > 0
                && let Some(pkt) = try_parse_video_packet_header(reader, vol, &vop, mb_count)?
            {
                if pkt.macroblock_number < mb_idx {
                    return Err(MovError::Corrupt(
                        "video packet macroblock_number regressed",
                    ));
                }
                while mb_idx < pkt.macroblock_number {
                    let mx = mb_idx % self.mb_width;
                    let my = mb_idx / self.mb_width;
                    self.copy_not_coded_mb(mx, my, mb_idx, slice_id);
                    mb_idx += 1;
                }
                slice_id += 1;
                quant = pkt.quant;
                if let Some(thr) = pkt.intra_dc_vlc_thr {
                    vop.intra_dc_vlc_thr = thr;
                }
                if let Some(fc) = pkt.fcode_forward {
                    vop.fcode_forward = fc;
                }
            }

            let mb_x = mb_idx % self.mb_width;
            let mb_y = mb_idx / self.mb_width;

            match vop.coding_type {
                VopCodingType::Intra => {
                    let mcbpc = loop {
                        let m = decode_mcbpc_intra(reader)?;
                        if m.mb_type != MbType::Stuffing {
                            break m;
                        }
                    };
                    let ac_pred_flag = reader.read_bit()?;
                    let cbpy = decode_cbpy(reader, true)?;
                    if mcbpc.mb_type == MbType::IntraQ {
                        let dquant = reader.read_bits(2)? as usize;
                        quant =
                            (i16::from(quant) + i16::from(DQUANT_TABLE[dquant])).clamp(1, 31) as u8;
                    }
                    let cbp = (cbpy << 2) | mcbpc.cbpc;
                    self.decode_intra_mb(
                        reader,
                        vol,
                        &vop,
                        mb_x,
                        mb_y,
                        mb_idx,
                        slice_id,
                        quant,
                        ac_pred_flag,
                        cbp,
                    )?;
                }
                VopCodingType::Predictive => {
                    let mut not_coded;
                    let mut mcbpc;
                    loop {
                        not_coded = reader.read_bit()?;
                        if not_coded {
                            mcbpc = tables::Mcbpc {
                                mb_type: MbType::Inter,
                                cbpc: 0,
                            };
                            break;
                        }
                        mcbpc = decode_mcbpc_inter(reader)?;
                        if mcbpc.mb_type != MbType::Stuffing {
                            break;
                        }
                    }

                    if not_coded {
                        self.copy_not_coded_mb(mb_x, mb_y, mb_idx, slice_id);
                    } else if mcbpc.mb_type.is_intra() {
                        let ac_pred_flag = reader.read_bit()?;
                        let cbpy = decode_cbpy(reader, true)?;
                        if mcbpc.mb_type == MbType::IntraQ {
                            let dquant = reader.read_bits(2)? as usize;
                            quant = (i16::from(quant) + i16::from(DQUANT_TABLE[dquant]))
                                .clamp(1, 31) as u8;
                        }
                        let cbp = (cbpy << 2) | mcbpc.cbpc;
                        self.decode_intra_mb(
                            reader,
                            vol,
                            &vop,
                            mb_x,
                            mb_y,
                            mb_idx,
                            slice_id,
                            quant,
                            ac_pred_flag,
                            cbp,
                        )?;
                    } else {
                        let cbpy = decode_cbpy(reader, false)?;
                        if mcbpc.mb_type == MbType::InterQ {
                            let dquant = reader.read_bits(2)? as usize;
                            quant = (i16::from(quant) + i16::from(DQUANT_TABLE[dquant]))
                                .clamp(1, 31) as u8;
                        }
                        let cbp = (cbpy << 2) | mcbpc.cbpc;
                        self.decode_inter_mb(
                            reader,
                            vol,
                            &vop,
                            mb_x,
                            mb_y,
                            mb_idx,
                            slice_id,
                            quant,
                            mcbpc.mb_type,
                            cbp,
                        )?;
                    }
                }
            }

            mb_idx += 1;
        }

        Ok(())
    }

    fn copy_not_coded_mb(&mut self, mb_x: usize, mb_y: usize, mb_idx: usize, slice_id: u32) {
        self.mb_is_intra[mb_idx] = false;
        self.mb_slice[mb_idx] = slice_id;
        self.mb_mvs[mb_idx] = [(0, 0); 4];

        copy_block(
            &self.ref_y,
            &mut self.cur_y,
            self.y_stride,
            mb_x * 16,
            mb_y * 16,
            16,
            16,
        );
        copy_block(
            &self.ref_cb,
            &mut self.cur_cb,
            self.c_stride,
            mb_x * 8,
            mb_y * 8,
            8,
            8,
        );
        copy_block(
            &self.ref_cr,
            &mut self.cur_cr,
            self.c_stride,
            mb_x * 8,
            mb_y * 8,
            8,
            8,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_intra_mb(
        &mut self,
        reader: &mut BitReader<'_>,
        vol: &VolHeader,
        vop: &VopHeader,
        mb_x: usize,
        mb_y: usize,
        mb_idx: usize,
        slice_id: u32,
        quant: u8,
        ac_pred_flag: bool,
        cbp: u8,
    ) -> Result<(), MovError> {
        self.mb_is_intra[mb_idx] = true;
        self.mb_quant[mb_idx] = quant;
        self.mb_slice[mb_idx] = slice_id;
        self.mb_mvs[mb_idx] = [(0, 0); 4];

        let use_intra_dc_vlc = quant < INTRA_DC_VLC_THR[usize::from(vop.intra_dc_vlc_thr)];

        for b in 0..4usize {
            let bx = mb_x * 2 + (b & 1);
            let by = mb_y * 2 + (b >> 1);
            let coded_ac = (cbp & (1 << (5 - b))) != 0;
            let mut block = self.decode_intra_block(
                reader,
                vol,
                true,
                0,
                bx,
                by,
                slice_id,
                quant,
                use_intra_dc_vlc,
                ac_pred_flag,
                coded_ac,
            )?;
            let off = (by * 8) * self.y_stride + bx * 8;
            idct_put(&mut block, &mut self.cur_y[off..], self.y_stride);
        }

        let mut cb_block = self.decode_intra_block(
            reader,
            vol,
            false,
            1,
            mb_x,
            mb_y,
            slice_id,
            quant,
            use_intra_dc_vlc,
            ac_pred_flag,
            (cbp & 2) != 0,
        )?;
        let c_off = (mb_y * 8) * self.c_stride + mb_x * 8;
        idct_put(&mut cb_block, &mut self.cur_cb[c_off..], self.c_stride);

        let mut cr_block = self.decode_intra_block(
            reader,
            vol,
            false,
            2,
            mb_x,
            mb_y,
            slice_id,
            quant,
            use_intra_dc_vlc,
            ac_pred_flag,
            (cbp & 1) != 0,
        )?;
        idct_put(&mut cr_block, &mut self.cur_cr[c_off..], self.c_stride);

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_intra_block(
        &mut self,
        reader: &mut BitReader<'_>,
        vol: &VolHeader,
        is_luma: bool,
        plane: u8,
        bx: usize,
        by: usize,
        slice_id: u32,
        quant: u8,
        use_intra_dc_vlc: bool,
        ac_pred_flag: bool,
        coded_ac: bool,
    ) -> Result<[i32; 64], MovError> {
        let bw = if is_luma {
            self.mb_width * 2
        } else {
            self.mb_width
        };
        let cur_idx = by * bw + bx;

        let nb_mb_of = |nb_bx: usize, nb_by: usize| -> usize {
            if is_luma {
                (nb_by >> 1) * self.mb_width + (nb_bx >> 1)
            } else {
                nb_by * self.mb_width + nb_bx
            }
        };

        let a_info = if bx > 0 {
            let mb = nb_mb_of(bx - 1, by);
            if self.mb_slice[mb] == slice_id && self.mb_is_intra[mb] {
                Some((by * bw + (bx - 1), mb))
            } else {
                None
            }
        } else {
            None
        };
        let b_info = if bx > 0 && by > 0 {
            let mb = nb_mb_of(bx - 1, by - 1);
            if self.mb_slice[mb] == slice_id && self.mb_is_intra[mb] {
                Some(((by - 1) * bw + (bx - 1), mb))
            } else {
                None
            }
        } else {
            None
        };
        let c_info = if by > 0 {
            let mb = nb_mb_of(bx, by - 1);
            if self.mb_slice[mb] == slice_id && self.mb_is_intra[mb] {
                Some(((by - 1) * bw + bx, mb))
            } else {
                None
            }
        } else {
            None
        };

        let (dc_buf, ac_top_buf, ac_left_buf) = match plane {
            0 => (
                &mut self.luma_dc,
                &mut self.luma_ac_top,
                &mut self.luma_ac_left,
            ),
            1 => (&mut self.cb_dc, &mut self.cb_ac_top, &mut self.cb_ac_left),
            _ => (&mut self.cr_dc, &mut self.cr_ac_top, &mut self.cr_ac_left),
        };

        let dc_a = a_info.map_or(1024i32, |(idx, _)| i32::from(dc_buf[idx]));
        let dc_b = b_info.map_or(1024i32, |(idx, _)| i32::from(dc_buf[idx]));
        let dc_c = c_info.map_or(1024i32, |(idx, _)| i32::from(dc_buf[idx]));

        let pred_from_top = (dc_a - dc_b).abs() < (dc_b - dc_c).abs();
        let dc_pred_f = if pred_from_top { dc_c } else { dc_a };
        let scaler = dc_scaler(quant, is_luma);
        let dc_pred_q = div_round(dc_pred_f, scaler);

        let scan = if !ac_pred_flag {
            &ZIGZAG_SCAN
        } else if pred_from_top {
            &ALT_HORIZONTAL_SCAN
        } else {
            &ALT_VERTICAL_SCAN
        };

        let mut qf = [0i32; 64];
        if use_intra_dc_vlc {
            let dc_size = if is_luma {
                decode_dc_size_luma(reader)?
            } else {
                decode_dc_size_chroma(reader)?
            };
            qf[0] = decode_dc_diff(reader, dc_size)?;
            if coded_ac {
                decode_tcoef_block(reader, true, 1, scan, &mut qf)?;
            }
        } else if coded_ac {
            decode_tcoef_block(reader, true, 0, scan, &mut qf)?;
        }

        qf[0] += dc_pred_q;
        let f_dc = (qf[0] * scaler).clamp(-2048, 2047);
        dc_buf[cur_idx] = f_dc as i16;

        if ac_pred_flag {
            let cur_q = i32::from(quant);
            if pred_from_top {
                if let Some((c_idx, c_mb)) = c_info {
                    let nb_q = i32::from(self.mb_quant[c_mb]);
                    let pred_row = ac_top_buf[c_idx];
                    for u in 1..8 {
                        let pred = if nb_q == cur_q {
                            i32::from(pred_row[u - 1])
                        } else {
                            div_round(i32::from(pred_row[u - 1]) * nb_q, cur_q)
                        };
                        qf[u] = (qf[u] + pred).clamp(-2048, 2047);
                    }
                }
            } else if let Some((a_idx, a_mb)) = a_info {
                let nb_q = i32::from(self.mb_quant[a_mb]);
                let pred_col = ac_left_buf[a_idx];
                for v in 1..8 {
                    let pred = if nb_q == cur_q {
                        i32::from(pred_col[v - 1])
                    } else {
                        div_round(i32::from(pred_col[v - 1]) * nb_q, cur_q)
                    };
                    qf[v * 8] = (qf[v * 8] + pred).clamp(-2048, 2047);
                }
            }
        }

        let mut top_save = [0i16; 7];
        let mut left_save = [0i16; 7];
        for i in 1..8 {
            top_save[i - 1] = qf[i].clamp(-2048, 2047) as i16;
            left_save[i - 1] = qf[i * 8].clamp(-2048, 2047) as i16;
        }
        ac_top_buf[cur_idx] = top_save;
        ac_left_buf[cur_idx] = left_save;

        let mut f = [0i32; 64];
        f[0] = f_dc;
        dequantize_block(
            &qf,
            &mut f,
            true,
            quant,
            vol.quant_type_mpeg,
            &vol.intra_quant_matrix,
        );
        Ok(f)
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_inter_mb(
        &mut self,
        reader: &mut BitReader<'_>,
        vol: &VolHeader,
        vop: &VopHeader,
        mb_x: usize,
        mb_y: usize,
        mb_idx: usize,
        slice_id: u32,
        quant: u8,
        mb_type: MbType,
        cbp: u8,
    ) -> Result<(), MovError> {
        self.mb_is_intra[mb_idx] = false;
        self.mb_quant[mb_idx] = quant;
        self.mb_slice[mb_idx] = slice_id;

        let y_h = self.mb_height * 16;
        let c_h = self.mb_height * 8;

        let (cmv_x, cmv_y) = if mb_type == MbType::Inter4v {
            let mut mvs = [(0i16, 0i16); 4];
            self.mb_mvs[mb_idx] = mvs;
            for b in 0..4usize {
                let (px, py) = self.predict_mv(mb_x, mb_y, mb_idx, b, slice_id);
                let mx = decode_mv_component(reader, px, vop.fcode_forward)?;
                let my = decode_mv_component(reader, py, vop.fcode_forward)?;
                mvs[b] = (mx as i16, my as i16);
                self.mb_mvs[mb_idx][b] = mvs[b];
            }
            for (b, &(mx, my)) in mvs.iter().enumerate() {
                let bx = mb_x * 16 + (b & 1) * 8;
                let by = mb_y * 16 + (b >> 1) * 8;
                mc_block(
                    &self.ref_y,
                    &mut self.cur_y,
                    self.y_stride,
                    y_h,
                    bx,
                    by,
                    8,
                    8,
                    i32::from(mx),
                    i32::from(my),
                    vop.rounding_type,
                );
            }
            let cx = chroma_mv_4mv([
                i32::from(mvs[0].0),
                i32::from(mvs[1].0),
                i32::from(mvs[2].0),
                i32::from(mvs[3].0),
            ]);
            let cy = chroma_mv_4mv([
                i32::from(mvs[0].1),
                i32::from(mvs[1].1),
                i32::from(mvs[2].1),
                i32::from(mvs[3].1),
            ]);
            (cx, cy)
        } else {
            let (px, py) = self.predict_mv(mb_x, mb_y, mb_idx, 0, slice_id);
            let mx = decode_mv_component(reader, px, vop.fcode_forward)?;
            let my = decode_mv_component(reader, py, vop.fcode_forward)?;
            self.mb_mvs[mb_idx] = [(mx as i16, my as i16); 4];
            mc_block(
                &self.ref_y,
                &mut self.cur_y,
                self.y_stride,
                y_h,
                mb_x * 16,
                mb_y * 16,
                16,
                16,
                mx,
                my,
                vop.rounding_type,
            );
            (chroma_mv_1mv(mx), chroma_mv_1mv(my))
        };

        mc_block(
            &self.ref_cb,
            &mut self.cur_cb,
            self.c_stride,
            c_h,
            mb_x * 8,
            mb_y * 8,
            8,
            8,
            cmv_x,
            cmv_y,
            vop.rounding_type,
        );
        mc_block(
            &self.ref_cr,
            &mut self.cur_cr,
            self.c_stride,
            c_h,
            mb_x * 8,
            mb_y * 8,
            8,
            8,
            cmv_x,
            cmv_y,
            vop.rounding_type,
        );

        for b in 0..4usize {
            if (cbp & (1 << (5 - b))) != 0 {
                let mut qf = [0i32; 64];
                decode_tcoef_block(reader, false, 0, &ZIGZAG_SCAN, &mut qf)?;
                let mut f = [0i32; 64];
                dequantize_block(
                    &qf,
                    &mut f,
                    false,
                    quant,
                    vol.quant_type_mpeg,
                    &vol.inter_quant_matrix,
                );
                let bx = mb_x * 16 + (b & 1) * 8;
                let by = mb_y * 16 + (b >> 1) * 8;
                let off = by * self.y_stride + bx;
                idct_add(&mut f, &mut self.cur_y[off..], self.y_stride);
            }
        }

        let c_off = (mb_y * 8) * self.c_stride + mb_x * 8;
        if (cbp & 2) != 0 {
            let mut qf = [0i32; 64];
            decode_tcoef_block(reader, false, 0, &ZIGZAG_SCAN, &mut qf)?;
            let mut f = [0i32; 64];
            dequantize_block(
                &qf,
                &mut f,
                false,
                quant,
                vol.quant_type_mpeg,
                &vol.inter_quant_matrix,
            );
            idct_add(&mut f, &mut self.cur_cb[c_off..], self.c_stride);
        }
        if (cbp & 1) != 0 {
            let mut qf = [0i32; 64];
            decode_tcoef_block(reader, false, 0, &ZIGZAG_SCAN, &mut qf)?;
            let mut f = [0i32; 64];
            dequantize_block(
                &qf,
                &mut f,
                false,
                quant,
                vol.quant_type_mpeg,
                &vol.inter_quant_matrix,
            );
            idct_add(&mut f, &mut self.cur_cr[c_off..], self.c_stride);
        }

        Ok(())
    }

    fn predict_mv(
        &self,
        mb_x: usize,
        mb_y: usize,
        mb_idx: usize,
        block: usize,
        slice_id: u32,
    ) -> (i32, i32) {
        let left_mb = if mb_x > 0 && self.mb_slice[mb_idx - 1] == slice_id {
            Some(mb_idx - 1)
        } else {
            None
        };
        let top_mb = if mb_y > 0 && self.mb_slice[mb_idx - self.mb_width] == slice_id {
            Some(mb_idx - self.mb_width)
        } else {
            None
        };
        let top_right_mb = if mb_y > 0
            && mb_x + 1 < self.mb_width
            && self.mb_slice[mb_idx - self.mb_width + 1] == slice_id
        {
            Some(mb_idx - self.mb_width + 1)
        } else {
            None
        };

        let mv_of = |opt: Option<usize>, sub: usize| -> Option<(i32, i32)> {
            let idx = opt?;
            let (x, y) = self.mb_mvs[idx][sub];
            Some((i32::from(x), i32::from(y)))
        };

        let (c1, c2, c3) = match block {
            0 => (mv_of(left_mb, 1), mv_of(top_mb, 2), mv_of(top_right_mb, 2)),
            1 => (
                Some((
                    i32::from(self.mb_mvs[mb_idx][0].0),
                    i32::from(self.mb_mvs[mb_idx][0].1),
                )),
                mv_of(top_mb, 3),
                mv_of(top_right_mb, 2),
            ),
            2 => (
                mv_of(left_mb, 3),
                Some((
                    i32::from(self.mb_mvs[mb_idx][0].0),
                    i32::from(self.mb_mvs[mb_idx][0].1),
                )),
                Some((
                    i32::from(self.mb_mvs[mb_idx][1].0),
                    i32::from(self.mb_mvs[mb_idx][1].1),
                )),
            ),
            _ => (
                Some((
                    i32::from(self.mb_mvs[mb_idx][2].0),
                    i32::from(self.mb_mvs[mb_idx][2].1),
                )),
                Some((
                    i32::from(self.mb_mvs[mb_idx][0].0),
                    i32::from(self.mb_mvs[mb_idx][0].1),
                )),
                Some((
                    i32::from(self.mb_mvs[mb_idx][1].0),
                    i32::from(self.mb_mvs[mb_idx][1].1),
                )),
            ),
        };

        match (c1, c2, c3) {
            (None, None, None) => (0, 0),
            (Some(v), None, None) | (None, Some(v), None) | (None, None, Some(v)) => v,
            (a, b, c) => {
                let a = a.unwrap_or((0, 0));
                let b = b.unwrap_or((0, 0));
                let c = c.unwrap_or((0, 0));
                (median3(a.0, b.0, c.0), median3(a.1, b.1, c.1))
            }
        }
    }
}

#[inline]
fn median3(a: i32, b: i32, c: i32) -> i32 {
    a + b + c - a.min(b).min(c) - a.max(b).max(c)
}

#[inline]
fn div_round(num: i32, den: i32) -> i32 {
    if num >= 0 {
        (num + (den >> 1)) / den
    } else {
        (num - (den >> 1)) / den
    }
}

#[inline]
fn decode_mv_component(reader: &mut BitReader<'_>, pred: i32, fcode: u8) -> Result<i32, MovError> {
    let mvd_code = decode_mvd(reader)?;
    let f = 1i32 << (fcode - 1);
    let delta = if mvd_code == 0 || fcode == 1 {
        mvd_code
    } else {
        let residual = reader.read_bits(u32::from(fcode - 1))? as i32;
        let mag = (mvd_code.abs() - 1) * f + residual + 1;
        if mvd_code < 0 { -mag } else { mag }
    };

    let high = 32 * f - 1;
    let low = -32 * f;
    let range = 64 * f;
    let mut mv = pred + delta;
    if mv < low {
        mv += range;
    } else if mv > high {
        mv -= range;
    }
    Ok(mv)
}

fn decode_tcoef_block(
    reader: &mut BitReader<'_>,
    is_intra: bool,
    mut idx: usize,
    scan: &[u8; 64],
    qf: &mut [i32; 64],
) -> Result<(), MovError> {
    while idx < 64 {
        let tc = decode_tcoef(reader, is_intra)?;
        idx += usize::from(tc.run);
        if idx >= 64 {
            return Err(MovError::Corrupt("TCOEF run exceeds block size"));
        }
        qf[scan[idx] as usize] = i32::from(tc.level);
        idx += 1;
        if tc.last {
            return Ok(());
        }
    }
    Err(MovError::Corrupt("TCOEF stream missing last coefficient"))
}

fn dequantize_block(
    qf: &[i32; 64],
    f: &mut [i32; 64],
    is_intra: bool,
    quant: u8,
    quant_type_mpeg: bool,
    matrix: &[u8; 64],
) {
    let q = i32::from(quant);
    let start = usize::from(is_intra);

    if !quant_type_mpeg {
        let sub = if (q & 1) == 0 { 1 } else { 0 };
        for k in start..64 {
            let level = qf[k];
            if level == 0 {
                continue;
            }
            let mag = q * (2 * level.abs() + 1) - sub;
            let val = if level > 0 { mag } else { -mag };
            f[k] = val.clamp(-2048, 2047);
        }
        return;
    }

    let mut sum = if is_intra { f[0] } else { 0 };
    for k in start..64 {
        let level = qf[k];
        if level == 0 {
            continue;
        }
        let w = i32::from(matrix[k]);
        let mag = if is_intra {
            (2 * level.abs() * w * q) / 16
        } else {
            ((2 * level.abs() + 1) * w * q) / 16
        };
        let val = if level > 0 { mag } else { -mag };
        let sat = val.clamp(-2048, 2047);
        f[k] = sat;
        sum += sat;
    }

    if (sum & 1) == 0 {
        f[63] ^= 1;
    }
}
