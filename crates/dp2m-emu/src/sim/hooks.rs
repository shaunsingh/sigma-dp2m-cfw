use std::cell::RefCell;
use std::rc::Rc;

use crate::arm9::{Cpu, HookAction, SDRAM_BASE};
use crate::image::CameraModel;

use super::isp::{wb_q7_matrix, ycbcr_to_rgb};
use super::{
    CaptureFrame, HEAP_HI, HEAP_LO, HeapBlock, HwState, LCD_H, LCD_W, LV_H, OpenSdFile,
    PB_PLANE_C_LEN, PB_PLANE_Y_LEN, SCRATCH_VA, normalize_sd_name, sd_alias83,
};
use crate::stock::{ADC_IDLE, PB_VBUF_DEFAULT_VA, PB_VBUFS, StockMap, UITRON};

pub(crate) fn install_m6m_hooks(cpu: &mut Cpu, hw: &Rc<RefCell<HwState>>, model: CameraModel) {
    let sm = model.stock();
    cpu.stub_range(UITRON.0, 0xA00B_8000, Some(0));
    install_im_rec(cpu, &im_rec_fns(model));
    install_kernel_hooks(cpu, hw, sm);
    cpu.stub(sm.diag_log_a, Some(0));
    cpu.stub(sm.diag_log_b, Some(0));
    cpu.stub(sm.disp_init_old, Some(0));
    cpu.add_hook(sm.read_boot_keys, |c| {
        let p = c.r[0];
        if p >= SDRAM_BASE {
            c.w32(p, 0);
        }
        HookAction::Return(Some(0))
    });
    cpu.add_hook(sm.adc_read, |c| {
        let Some(&v) = ADC_IDLE.get(c.r[0] as usize) else {
            return HookAction::Return(Some(0xFFFF));
        };
        let p = c.r[1];
        if p >= SDRAM_BASE {
            c.w32(p, v as u32);
        }
        HookAction::Return(Some(0))
    });

    for &(va, ret_r0) in &[(sm.libc_memcpy, true), (sm.libc_aeabi_memmove, false)] {
        cpu.add_hook(va, move |c| {
            let (dst, src, len) = (c.r[0], c.r[1], c.r[2] as usize);
            c.copy_within_bytes(dst, src, len);
            HookAction::Return(ret_r0.then_some(dst))
        });
    }
    cpu.add_hook(sm.libc_memset, |c| {
        let (dst, val, len) = (c.r[0], c.r[1] as u8, c.r[2] as usize);
        c.fill_bytes(dst, val, len);
        HookAction::Return(Some(dst))
    });
    cpu.add_hook(sm.libc_aeabi_memset, |c| {
        let (dst, len, val) = (c.r[0], c.r[1] as usize, c.r[2] as u8);
        c.fill_bytes(dst, val, len);
        HookAction::Return(None)
    });
    for &va in &[sm.libc_aeabi_memclr, sm.libc_aeabi_memclr4] {
        cpu.add_hook(va, |c| {
            let (dst, len) = (c.r[0], c.r[1] as usize);
            c.fill_bytes(dst, 0, len);
            HookAction::Return(None)
        });
    }

    // Milbeaut 2D DMA rectangular fill: (mode=r0, fill=r1, stride=r2, dst=r3, [sp]=w_bytes, [sp+4]=rows)
    cpu.add_hook(sm.dma_rect_fill, |c| {
        let fill = c.r[1] as u8;
        let stride = c.r[2];
        let dst = c.r[3];
        let sp = c.r[13];
        let w_bytes = c.r32_be(sp) as usize;
        let rows = c.r32_be(sp.wrapping_add(4));
        if dst >= SDRAM_BASE && w_bytes > 0 && rows > 0 && rows <= 4096 && stride <= 16384 {
            for r in 0..rows {
                if let Some(va) = dst.checked_add(r.saturating_mul(stride)) {
                    c.fill_bytes(va, fill, w_bytes);
                }
            }
        }
        HookAction::Return(Some(0))
    });

    // Milbeaut 2D DMA copy with mode arg: (mode=r0, src=r1, src_stride=r2, dst_stride=r3, [sp]=dst, [sp+4]=w_bytes, [sp+8]=rows)
    cpu.add_hook(sm.dma_2d_copy_mode, |c| {
        let src = c.r[1];
        let src_stride = c.r[2];
        let dst_stride = c.r[3];
        let sp = c.r[13];
        let dst = c.r32_be(sp);
        let w_bytes = c.r32_be(sp.wrapping_add(4)) as usize;
        let rows = c.r32_be(sp.wrapping_add(8));
        dma_copy_2d(c, src, src_stride, dst, dst_stride, w_bytes, rows);
        HookAction::Return(Some(0))
    });

    // Milbeaut 2D DMA block copy: (src=r0, src_stride=r1, dst_stride=r2, dst=r3, [sp]=w_bytes, [sp+4]=rows)
    cpu.add_hook(sm.dma_2d_copy, |c| {
        let src = c.r[0];
        let src_stride = c.r[1];
        let dst_stride = c.r[2];
        let dst = c.r[3];
        let sp = c.r[13];
        let w_bytes = c.r32_be(sp) as usize;
        let rows = c.r32_be(sp.wrapping_add(4));
        dma_copy_2d(c, src, src_stride, dst, dst_stride, w_bytes, rows);
        HookAction::Return(Some(0))
    });

    // Milbeaut 1D DMA copy: (dst=r0, src=r1, len=r2)
    cpu.add_hook(sm.dma_mem_copy, |c| {
        let (dst, src, len) = (c.r[0], c.r[1], c.r[2] as usize);
        c.copy_within_bytes(dst, src, len);
        HookAction::Return(Some(0))
    });

    cpu.stub(sm.rec_counter_set, None);
    cpu.stub(sm.rec_counter_get, Some(0));
    cpu.stub(sm.nv_sync, None);
    cpu.stub(sm.nv_busy, Some(0));
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.rtc_get, move |c| {
            let p = c.r[0];
            if p >= SDRAM_BASE {
                let (y, m, d) = st.borrow().rtc_date;
                c.w16(p, y);
                c.w8(p + 2, m);
                c.w8(p + 3, d);
                c.w8(p + 4, 12);
                c.w8(p + 5, 0);
                c.w8(p + 6, 0);
                c.w8(p + 7, 5);
            }
            HookAction::Return(None)
        });
    }

    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.nor_read, move |c| {
            let off = c.r[0] as usize;
            let n = c.r[1] as usize;
            let buf = c.r[2];
            let s = st.borrow();
            if off < s.nor.len() {
                let end = (off + n).min(s.nor.len());
                c.write_bytes(buf, &s.nor[off..end]);
            }
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.nor_write, move |c| {
            let off = c.r[0] as usize;
            let n = c.r[1] as usize;
            let buf = c.r[2];
            let mut s = st.borrow_mut();
            if off < s.nor.len() {
                let end = (off + n).min(s.nor.len());
                c.read_bytes(buf, &mut s.nor[off..end]);
            }
            HookAction::Return(Some(0))
        });
    }

    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.malloc, move |c| {
            let Some(sz) = heap_size(c.r[0]) else {
                return HookAction::Return(Some(0));
            };
            HookAction::Return(Some(heap_alloc(&mut st.borrow_mut(), sz, true)))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.calloc, move |c| {
            let Some(sz) = c.r[0].checked_mul(c.r[1]).and_then(heap_size) else {
                return HookAction::Return(Some(0));
            };
            let ptr = heap_alloc(&mut st.borrow_mut(), sz, true);
            if ptr != 0 {
                c.fill_bytes(ptr, 0, sz as usize);
            }
            HookAction::Return(Some(ptr))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.free, move |c| {
            heap_free(&mut st.borrow_mut(), c.r[0]);
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.realloc, move |c| {
            let ptr = c.r[0];
            let new_sz = c.r[1];
            if ptr == 0 {
                let Some(sz) = heap_size(new_sz) else {
                    return HookAction::Return(Some(0));
                };
                return HookAction::Return(Some(heap_alloc(&mut st.borrow_mut(), sz, true)));
            }
            if new_sz == 0 {
                heap_free(&mut st.borrow_mut(), ptr);
                return HookAction::Return(Some(0));
            }
            let Some(aligned) = heap_size(new_sz) else {
                return HookAction::Return(Some(0));
            };
            let mut s = st.borrow_mut();
            if let Some(pos) = s.alloc_caps.iter().position(|&(va, _, _)| va == ptr) {
                let old_cap = s.alloc_caps[pos].1;
                if aligned <= old_cap {
                    return HookAction::Return(Some(ptr));
                }
                let new_ptr = heap_alloc(&mut s, aligned, true);
                if new_ptr != 0 {
                    let src_off = (ptr - SDRAM_BASE) as usize;
                    let dst_off = (new_ptr - SDRAM_BASE) as usize;
                    c.sdram_mut().copy_within(src_off..src_off + old_cap as usize, dst_off);
                    heap_free(&mut s, ptr);
                }
                return HookAction::Return(Some(new_ptr));
            }
            HookAction::Return(Some(heap_alloc(&mut s, aligned, true)))
        });
    }

    // At 0xA0042B4E, r6/r5 are the event type/value and r7 is the return code
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.screen_post_mbox, move |c| {
            st.borrow_mut().events.push_back((c.r[6], c.r[5]));
            c.r[7] = 0;
            HookAction::Jump(sm.screen_post_ret | 1)
        });
    }

    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.ae_sensor_ev100, move |_| {
            HookAction::Return(Some(st.borrow().scene_ev100_q16 as u32))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.lv_active, move |_| HookAction::Return(Some(st.borrow().lv_active as u32)));
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.accel_x, move |_| HookAction::Return(Some((st.borrow().accel_x as u8) as u32)));
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.accel_y, move |_| HookAction::Return(Some((st.borrow().accel_y as u8) as u32)));
    }

    // Firmware reads signed Q7 coefficients at offsets +10..+27 of the returned CC packet
    for &va in &[sm.get_lv_cc7, sm.get_lv_ccn] {
        cpu.add_hook(va, move |c| {
            let dst = c.r[0];
            let wb = wb_q7_matrix(c, sm);
            let mut buf = [0u8; 28];
            for (k, &v) in wb.iter().enumerate() {
                let raw = ((v as i16) as u16) & 0x0FFF;
                buf[10 + k * 2..12 + k * 2].copy_from_slice(&raw.to_be_bytes());
            }
            c.write_bytes(dst, &buf);
            HookAction::Return(None)
        });
    }

    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.b2y_set_mat, move |c| {
            let ptr = c.r[0];
            let mut m = [0i32; 9];
            for (i, slot) in m.iter_mut().enumerate() {
                let raw = c.r16_be(ptr + (i as u32) * 2);
                *slot = if raw & 0x800 != 0 {
                    ((raw | 0xF000) as i16) as i32
                } else {
                    (raw & 0x7FF) as i32
                };
            }
            st.borrow_mut().b2y_mat = m;
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.b2y_set_mcas, move |c| {
            let en = c.r[0] != 0;
            let ptr = c.r[1];
            let mut s = st.borrow_mut();
            s.b2y_mcas_calls += 1;
            s.b2y_mcas_en = en;
            if en && ptr != 0 {
                for (sec, m) in s.b2y_mcas.iter_mut().enumerate() {
                    let base = ptr + 0x40 + (sec as u32) * 0x1E;
                    for (k, dst) in m.iter_mut().enumerate() {
                        *dst = c.r16_be(base + (k as u32) * 2) as i16 as i32;
                    }
                }
            }
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.b2y_set_mono, move |c| {
            let ptr = c.r[0];
            let mut s = st.borrow_mut();
            s.b2y_mono_en = c.r8(ptr + 1) != 0;
            s.b2y_mono_cb = c.r8(ptr + 6) as i8;
            s.b2y_mono_cr = c.r8(ptr + 7) as i8;
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.b2y_set_chroma, move |c| {
            let ptr = c.r[0];
            st.borrow_mut().b2y_chroma_gain = c.r8(ptr + 0x11);
            HookAction::Return(Some(0))
        });
    }
    cpu.stub(sm.b2y_set_sharp_lut, Some(0));
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.b2y_set_gamma, move |c| {
            let lut_ptr = c.r[1];
            let sz = c.r[2] as usize;
            if sz >= 1024 {
                c.read_bytes(lut_ptr, &mut st.borrow_mut().b2y_gamma);
            }
            HookAction::Return(Some(0))
        });
    }

    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.pb_select_vbuf, move |c| {
            let mask = c.r[0];
            let va = if mask.is_power_of_two() && mask <= 8 {
                PB_VBUFS[mask.trailing_zeros() as usize]
            } else {
                PB_VBUF_DEFAULT_VA
            };
            st.borrow_mut().pb_vbuf_va = va;
            HookAction::Return(Some(0))
        });
    }
    cpu.stub(sm.pb_dec_init, Some(1));
    cpu.stub(sm.pb_hw_jpeg_dec, Some(0));
    cpu.stub(sm.sd_mount_status, Some(3));
    cpu.stub(sm.dcf_scan_ready, Some(1));
    cpu.stub(sm.dcf_sync_cur, Some(0));
    cpu.add_hook(sm.sd_free_space, |c| {
        if c.r[0] >= SDRAM_BASE {
            c.w32(c.r[0], 999);
        }
        if c.r[1] >= SDRAM_BASE {
            c.w32(c.r[1], 999);
        }
        HookAction::Return(Some(0))
    });
    for &va in &[sm.dcf_count_images, sm.dcf_get_total] {
        let st = Rc::clone(hw);
        cpu.add_hook(va, move |c| {
            let n = st.borrow().captures.len() as u32;
            c.w32(sm.dcf_dir_counts, n);
            HookAction::Return(Some(n))
        });
    }
    for (va, mode) in [(sm.pb_step_or_cur, None), (sm.dcf_step_next, Some(1)), (sm.dcf_step_prev, Some(2))] {
        let st = Rc::clone(hw);
        cpu.add_hook(va, move |c| {
            let mut s = st.borrow_mut();
            let len = s.captures.len();
            if len == 0 {
                return HookAction::Return(Some(0));
            }
            let cur = s.dcf_cur.min(len - 1);
            s.dcf_cur = match mode.unwrap_or(c.r[0]) {
                1 => (cur + 1) % len,
                2 => if cur == 0 { len - 1 } else { cur - 1 },
                _ => cur,
            };
            HookAction::Return(Some((s.dcf_cur + 1) as u32))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.dcf_get_file_info, move |c| {
            let idx = c.r[0] as usize;
            let p_dir = c.r[1];
            let p_fnum = c.r[2];
            let p_ftype = c.r[3];
            let sp = c.r[13];
            let p_a1 = c.r32_be(sp);
            let p_a2 = c.r32_be(sp.wrapping_add(4));
            let s = st.borrow();
            if idx < 1 || idx > s.captures.len() {
                return HookAction::Return(Some((-1i32) as u32));
            }
            if p_dir >= SDRAM_BASE {
                c.w32(p_dir, 100);
            }
            if p_fnum >= SDRAM_BASE {
                c.w32(p_fnum, idx as u32);
            }
            if p_ftype >= SDRAM_BASE {
                c.w16(p_ftype, 1); // JPEG
            }
            if p_a1 >= SDRAM_BASE {
                c.w32(p_a1, 0);
            }
            if p_a2 >= SDRAM_BASE {
                c.w32(p_a2, 0);
            }
            HookAction::Return(Some(0))
        });
    }
    for &va in &[sm.dcf_read_jpeg_exif, sm.dcf_read_x3f_exif] {
        let st = Rc::clone(hw);
        cpu.add_hook(va, move |c| {
            let idx = c.r[0] as usize;
            let exif_main = c.r[1];
            let exif_ext = c.r[2];
            let s = st.borrow();
            let Some(cap) = idx.checked_sub(1).and_then(|i| s.captures.get(i)) else {
                return HookAction::Return(Some((-1i32) as u32));
            };
            if exif_main >= SDRAM_BASE {
                populate_exif_main(c, exif_main, idx as u16, cap, model);
            }
            if exif_ext >= SDRAM_BASE {
                populate_exif_ext(c, exif_ext, idx);
            }
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.dcf_get_cur, move |_| {
            let s = st.borrow();
            let cur = if s.captures.is_empty() {
                0
            } else {
                (s.dcf_cur.min(s.captures.len() - 1) + 1) as u32
            };
            HookAction::Return(Some(cur))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.dcf_set_cur, move |c| {
            let req = c.r[0] as usize;
            let mut s = st.borrow_mut();
            if req >= 1 && req <= s.captures.len() {
                s.dcf_cur = req - 1;
                HookAction::Return(Some(1))
            } else {
                HookAction::Return(Some(0))
            }
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.dcf_get_entry, move |c| {
            let idx = c.r[0] as usize;
            let out = c.r[1];
            if out >= SDRAM_BASE {
                let d = (out - SDRAM_BASE) as usize;
                c.sdram_mut()[d..d + 0x20].fill(0);
                let s = st.borrow();
                if idx >= 1 && idx <= s.captures.len() {
                    let cap = &s.captures[idx - 1];
                    c.w16(out + 2, cap.width);
                    c.w16(out + 4, cap.height);
                    c.w8(out + 0x10, 3); // FINE JPEG
                    return HookAction::Return(Some(1));
                }
            }
            HookAction::Return(Some(0))
        });
    }

    for &va in &[sm.pb_open_jpeg_a, sm.pb_open_jpeg_b, sm.pb_open_image_a, sm.pb_open_image_b] {
        let st = Rc::clone(hw);
        cpu.add_hook(va, move |c| {
            let idx = c.r[0] as usize;
            let raw_buf = c.r[1];
            let yuv_buf = c.r[2];
            let sp = c.r[13];
            let dec_ctx = c.r32_be(sp);
            let exif_main = c.r32_be(sp.wrapping_add(4));
            let exif_ext = c.r32_be(sp.wrapping_add(8));

            let mut s = st.borrow_mut();
            if idx < 1 || idx > s.captures.len() {
                return HookAction::Return(Some(0));
            }
            s.dcf_cur = idx - 1;
            s.pb_open_idx = Some(idx - 1);
            let cap = &s.captures[idx - 1];

            if dec_ctx >= SDRAM_BASE {
                let d = (dec_ctx - SDRAM_BASE) as usize;
                c.sdram_mut()[d..d + 0x3C].fill(0);
                c.w16(dec_ctx, LCD_W as u16);
                c.w16(dec_ctx + 2, LCD_H as u16);
                c.w16(dec_ctx + 4, LCD_W as u16);
                c.w16(dec_ctx + 6, LCD_H as u16);
                c.w32(dec_ctx + 8, 2); // JPEG ready
                c.w32(dec_ctx + 0x14, 4096);
                let yuv = if yuv_buf >= SDRAM_BASE { yuv_buf } else { SCRATCH_VA };
                c.w32(dec_ctx + 0x18, yuv);
                c.w32(dec_ctx + 0x1C, yuv + PB_PLANE_Y_LEN as u32);
                c.w32(dec_ctx + 0x20, yuv + (PB_PLANE_Y_LEN + PB_PLANE_C_LEN) as u32);
                c.w32(dec_ctx + 0x24, raw_buf);
                c.w8(dec_ctx + 0x29, 1);
            }
            if exif_main >= SDRAM_BASE {
                populate_exif_main(c, exif_main, idx as u16, cap, model);
            }
            if exif_ext >= SDRAM_BASE {
                populate_exif_ext(c, exif_ext, idx);
            }
            HookAction::Return(Some(1))
        });
    }

    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.pb_decode_resample, move |c| {
            let dst_va = c.r[1];
            let dst_w = c.r[2] as usize;
            let dst_h = c.r[3] as usize;
            let sp = c.r[13];
            let stride = c.r32_be(sp) as usize;
            let out_desc = c.r32_be(sp.wrapping_add(4));

            let s = st.borrow();
            let idx = s.pb_open_idx.unwrap_or(s.dcf_cur);
            let Some(cap) = s.captures.get(idx) else {
                return HookAction::Return(Some(1));
            };
            let rgba = &cap.rgba;
            if dst_va < SDRAM_BASE || dst_w == 0 || dst_h == 0 || stride < dst_w {
                return HookAction::Return(Some(1));
            }

            // Match yuv_desc_init (0xA0127F9E) 4:2:0 plane spacing; center the 424 scanlines in the 480-line buffer
            let h_plane = dst_h.max(LCD_H);
            let y_base = (dst_va - SDRAM_BASE) as usize;
            let cb_base = y_base + stride * h_plane;
            let cr_base = cb_base + (stride * h_plane) / 4;
            let c_stride = stride / 2;

            let (img_h, y_pad) = if dst_w == LCD_W && dst_h == LCD_H {
                (LV_H, (LCD_H - LV_H) / 2)
            } else {
                (dst_h & !1, 0)
            };

            let sdram = c.sdram_mut();
            if cr_base + (stride * h_plane) / 4 > sdram.len() {
                return HookAction::Return(Some(1));
            }
            sdram[y_base..y_base + stride * dst_h].fill(0);
            sdram[cb_base..cb_base + c_stride * (dst_h / 2)].fill(128);
            sdram[cr_base..cr_base + c_stride * (dst_h / 2)].fill(128);

            for py in (0..img_h).step_by(2) {
                let dy0 = y_pad + py;
                let dy1 = dy0 + 1;
                let sy0 = (py * LV_H / img_h).min(LV_H - 1);
                let sy1 = ((py + 1) * LV_H / img_h).min(LV_H - 1);
                let c_row = cb_base + (dy0 / 2) * c_stride;
                let cr_row = cr_base + (dy0 / 2) * c_stride;

                for px in (0..dst_w).step_by(2) {
                    let sx0 = (px * LCD_W / dst_w).min(LCD_W - 1);
                    let sx1 = ((px + 1) * LCD_W / dst_w).min(LCD_W - 1);
                    let coords = [(sx0, sy0), (sx1, sy0), (sx0, sy1), (sx1, sy1)];
                    let mut rs = 0i32;
                    let mut gs = 0i32;
                    let mut bs = 0i32;
                    let mut ys = [0u8; 4];
                    for (k, &(sx, sy)) in coords.iter().enumerate() {
                        let p = (sy * LCD_W + sx) * 4;
                        let r = rgba[p] as i32;
                        let g = rgba[p + 1] as i32;
                        let b = rgba[p + 2] as i32;
                        ys[k] = ((77 * r + 150 * g + 29 * b + 128) >> 8).clamp(0, 255) as u8;
                        rs += r;
                        gs += g;
                        bs += b;
                    }
                    sdram[y_base + dy0 * stride + px] = ys[0];
                    if px + 1 < dst_w {
                        sdram[y_base + dy0 * stride + px + 1] = ys[1];
                    }
                    if dy1 < dst_h {
                        sdram[y_base + dy1 * stride + px] = ys[2];
                        if px + 1 < dst_w {
                            sdram[y_base + dy1 * stride + px + 1] = ys[3];
                        }
                    }
                    let r_avg = (rs + 2) >> 2;
                    let g_avg = (gs + 2) >> 2;
                    let b_avg = (bs + 2) >> 2;
                    let cb = (((-43 * r_avg - 85 * g_avg + 128 * b_avg + 128) >> 8) + 128).clamp(0, 255) as u8;
                    let cr = (((128 * r_avg - 107 * g_avg - 21 * b_avg + 128) >> 8) + 128).clamp(0, 255) as u8;
                    sdram[c_row + px / 2] = cb;
                    sdram[cr_row + px / 2] = cr;
                }
            }

            if out_desc >= SDRAM_BASE {
                c.w16(out_desc, dst_w as u16);
                c.w16(out_desc + 2, dst_h as u16);
                c.w16(out_desc + 4, stride as u16);
                c.w16(out_desc + 6, ((dst_w + 15) & !15) as u16);
                c.w32(out_desc + 8, dst_va);
                c.w32(out_desc + 0x0C, SDRAM_BASE + cb_base as u32);
                c.w32(out_desc + 0x10, SDRAM_BASE + cr_base as u32);
            }
            HookAction::Return(Some(0))
        });
    }

    // stock_qv_black: black-fill bottom 54 rows of 640x480 YUV420 frame
    cpu.add_hook(sm.qv_black_fn, |c| {
        let planes = c.r[0];
        let w = c.r[1] as usize;
        let h = c.r[2] as usize;
        if planes >= SDRAM_BASE && w > 0 && h > 0 {
            let y_va = c.r32_be(planes);
            let cb_va = c.r32_be(planes + 4);
            let cr_va = c.r32_be(planes + 8);
            let sdram = c.sdram_mut();
            let y_len = w * h;
            let c_len = (w / 2) * (h / 2);
            if y_va >= SDRAM_BASE && (y_va - SDRAM_BASE) as usize + y_len <= sdram.len() {
                let o = (y_va - SDRAM_BASE) as usize;
                sdram[o..o + y_len].fill(0);
            }
            for va in [cb_va, cr_va] {
                if va >= SDRAM_BASE && (va - SDRAM_BASE) as usize + c_len <= sdram.len() {
                    let o = (va - SDRAM_BASE) as usize;
                    sdram[o..o + c_len].fill(0x80);
                }
            }
        }
        HookAction::Return(Some(0))
    });

    // milbeaut iip ycbcr420 -> planar rgb888 converter (0xA0054AB2) for SCREEN_PB R/G/B histograms
    cpu.add_hook(sm.pb_ycbcr_to_rgb_planar, |c| {
        let y_va = c.r[0];
        let cb_va = c.r[1];
        let cr_va = c.r[2];
        let w = c.r[3] as usize;
        let sp = c.r[13];
        let h = c.r32_be(sp) as usize;
        let plane_step = c.r32_be(sp.wrapping_add(4)) as usize;
        let rgb_va = c.r32_be(sp.wrapping_add(8));
        if y_va < SDRAM_BASE || cb_va < SDRAM_BASE || cr_va < SDRAM_BASE || rgb_va < SDRAM_BASE || w == 0 || h == 0 {
            return HookAction::Return(Some(0));
        }
        let y_off = (y_va - SDRAM_BASE) as usize;
        let cb_off = (cb_va - SDRAM_BASE) as usize;
        let cr_off = (cr_va - SDRAM_BASE) as usize;
        let r_off = (rgb_va - SDRAM_BASE) as usize;
        let g_off = r_off.saturating_add(plane_step);
        let b_off = g_off.saturating_add(plane_step);
        let cw = w / 2;
        let sdram = c.sdram_mut();
        if y_off + w * h > sdram.len()
            || cb_off + cw * (h / 2) > sdram.len()
            || cr_off + cw * (h / 2) > sdram.len()
            || b_off + w * h > sdram.len()
        {
            return HookAction::Return(Some(0));
        }
        for ry in 0..h {
            let cy = ry / 2;
            for rx in 0..w {
                let idx = ry * w + rx;
                let cidx = cy * cw + rx / 2;
                let [r, g, b] = ycbcr_to_rgb(
                    sdram[y_off + idx] as i32,
                    sdram[cb_off + cidx] as i32,
                    sdram[cr_off + cidx] as i32,
                );
                sdram[r_off + idx] = r;
                sdram[g_off + idx] = g;
                sdram[b_off + idx] = b;
            }
        }
        HookAction::Return(Some(0))
    });

    // milbeaut iip 256-bin byte-plane histogram engine (0xA004A7AC -> 0xA00B1D60)
    cpu.add_hook(sm.pb_iip_hist, |c| {
        let src_va = c.r[0];
        let w = c.r[1] as usize;
        let h = c.r[2] as usize;
        let hist_va = c.r[3];
        let out_flag_va = c.r32_be(c.r[13]);
        if src_va < SDRAM_BASE || hist_va < SDRAM_BASE || w == 0 || h == 0 {
            return HookAction::Return(Some(0));
        }
        let s_off = (src_va - SDRAM_BASE) as usize;
        let len = w.saturating_mul(h);
        let mut bins = [0u32; 256];
        {
            let sdram = c.sdram();
            if s_off + len > sdram.len() {
                return HookAction::Return(Some(0));
            }
            for &px in &sdram[s_off..s_off + len] {
                bins[px as usize] += 1;
            }
        }
        let h_off = (hist_va - SDRAM_BASE) as usize;
        if h_off + 1024 <= c.sdram().len() {
            for (i, &cnt) in bins.iter().enumerate() {
                c.w32(hist_va + (i as u32) * 4, cnt);
            }
        }
        if out_flag_va >= SDRAM_BASE {
            c.w8(out_flag_va, 0);
        }
        HookAction::Return(Some(0))
    });

    install_mdf_hooks(cpu, hw, sm);
}

fn read_cstr_sdram(c: &Cpu, va: u32, max_len: usize) -> Option<String> {
    let off = va.checked_sub(SDRAM_BASE)? as usize;
    let sdram = c.sdram();
    if off >= sdram.len() {
        return None;
    }
    let slice = &sdram[off..(off + max_len).min(sdram.len())];
    let nul = slice.iter().position(|&b| b == 0)?;
    std::str::from_utf8(&slice[..nul]).ok().map(str::to_owned)
}

/// SD file by exact key, else by the 8.3 alias of a name in the same directory
fn sd_lookup(files: &[(String, Rc<[u8]>)], key: &str) -> Option<Rc<[u8]>> {
    let (dir, leaf) = key.rsplit_once('\\').unwrap_or(("", key));
    files
        .iter()
        .find(|(k, _)| k == key)
        .or_else(|| {
            files.iter().find(|(k, _)| {
                let (kd, kl) = k.rsplit_once('\\').unwrap_or(("", k));
                kd == dir && sd_alias83(kl) == leaf
            })
        })
        .map(|(_, d)| Rc::clone(d))
}

fn install_mdf_hooks(cpu: &mut Cpu, hw: &Rc<RefCell<HwState>>, sm: &'static StockMap) {
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.mdf_open, move |c| {
            let Some(raw_path) = read_cstr_sdram(c, c.r[0], 128) else {
                return HookAction::Return(Some(-1i32 as u32));
            };
            let key = normalize_sd_name(&raw_path);
            let mut s = st.borrow_mut();
            let Some(data) = sd_lookup(&s.sd_files, &key) else {
                return HookAction::Return(Some(-1i32 as u32));
            };
            let Some(slot) = s.sd_fds.iter().position(Option::is_none) else {
                return HookAction::Return(Some(-1i32 as u32));
            };
            s.sd_fds[slot] = Some(OpenSdFile { data, pos: 0, wr: None });
            HookAction::Return(Some((slot as u32) + 3))
        });
    }
    {
        // create truncates like stock; written bytes commit to sd_files on close
        let st = Rc::clone(hw);
        cpu.add_hook(sm.mdf_create, move |c| {
            let Some(raw_path) = read_cstr_sdram(c, c.r[0], 128) else {
                return HookAction::Return(Some(-22i32 as u32));
            };
            let key = normalize_sd_name(&raw_path);
            let mut s = st.borrow_mut();
            let Some(slot) = s.sd_fds.iter().position(Option::is_none) else {
                return HookAction::Return(Some(-1i32 as u32));
            };
            s.sd_fds[slot] = Some(OpenSdFile { data: Rc::from(Vec::new()), pos: 0, wr: Some((key, Vec::new())) });
            HookAction::Return(Some((slot as u32) + 3))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.mdf_write, move |c| {
            let (fd, src, len, got_va) = (c.r[0] as i32, c.r[1], c.r[2] as usize, c.r[3]);
            if !out_in_sdram(c, got_va, 4, 4) || (len > 0 && !out_in_sdram(c, src, len, 1)) {
                return HookAction::Return(Some(-22i32 as u32));
            }
            let off = (src.wrapping_sub(SDRAM_BASE)) as usize;
            let bytes = if len > 0 { c.sdram()[off..off + len].to_vec() } else { Vec::new() };
            {
                let mut s = st.borrow_mut();
                let idx = (fd - 3) as usize;
                let Some((_, buf)) = (if fd >= 3 { s.sd_fds.get_mut(idx).and_then(Option::as_mut) } else { None })
                    .and_then(|f| f.wr.as_mut())
                else {
                    return HookAction::Return(Some(-9i32 as u32));
                };
                buf.extend_from_slice(&bytes);
            }
            c.w32(got_va, len as u32);
            HookAction::Return(Some(0))
        });
    }
    {
        // opendir(path, &handle) -> 0; readdir(handle, ent) -> 0 entry / 1 end; closedir(handle) -> 0
        let st = Rc::clone(hw);
        cpu.add_hook(sm.mdf_opendir, move |c| {
            let out = c.r[1];
            let Some(raw_path) = read_cstr_sdram(c, c.r[0], 128).filter(|_| out_in_sdram(c, out, 4, 4)) else {
                return HookAction::Return(Some(-22i32 as u32));
            };
            let dir = normalize_sd_name(&raw_path);
            let prefix = if dir.is_empty() { String::new() } else { format!("{}\\", dir.trim_end_matches('\\')) };
            let mut s = st.borrow_mut();
            let mut ents: Vec<(String, bool)> = Vec::new();
            for (k, _) in &s.sd_files {
                let Some(rest) = k.strip_prefix(&prefix) else { continue };
                let ent = match rest.split_once('\\') {
                    Some((d, _)) => (d.to_owned(), true),
                    None => (rest.to_owned(), false),
                };
                if !ents.contains(&ent) {
                    ents.push(ent);
                }
            }
            if ents.is_empty() && !prefix.is_empty() {
                return HookAction::Return(Some(-20i32 as u32));
            }
            let Some(slot) = s.sd_dirs.iter().position(Option::is_none) else {
                return HookAction::Return(Some(-1i32 as u32));
            };
            s.sd_dirs[slot] = Some((ents, 0));
            drop(s);
            c.w32(out, slot as u32 + 1);
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.mdf_readdir, move |c| {
            let ent_va = c.r[1];
            if !out_in_sdram(c, ent_va, 0x230, 4) {
                return HookAction::Return(Some(-22i32 as u32));
            }
            let next = {
                let mut s = st.borrow_mut();
                let Some((ents, pos)) = (c.r[0] as usize).checked_sub(1).and_then(|i| s.sd_dirs.get_mut(i)).and_then(Option::as_mut)
                else {
                    return HookAction::Return(Some(-9i32 as u32));
                };
                let e = ents.get(*pos).cloned();
                *pos += 1;
                e
            };
            let Some((name, is_dir)) = next else {
                return HookAction::Return(Some(1));
            };
            // +0 long name (empty for non-ASCII names outside CP932), +0x200 8.3 alias, +0x20D FAT attributes
            let mut ent = [0u8; 0x230];
            if name.is_ascii() {
                ent[..name.len().min(0x1FF)].copy_from_slice(&name.as_bytes()[..name.len().min(0x1FF)]);
            }
            let alias = sd_alias83(&name);
            ent[0x200..0x200 + alias.len().min(12)].copy_from_slice(&alias.as_bytes()[..alias.len().min(12)]);
            ent[0x20D] = if is_dir { 0x10 } else { 0x20 };
            c.write_bytes(ent_va, &ent);
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.mdf_closedir, move |c| {
            let mut s = st.borrow_mut();
            match (c.r[0] as usize).checked_sub(1).and_then(|i| s.sd_dirs.get_mut(i)) {
                Some(slot @ Some(_)) => {
                    *slot = None;
                    HookAction::Return(Some(0))
                }
                _ => HookAction::Return(Some(-9i32 as u32)),
            }
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.mdf_close, move |c| {
            let fd = c.r[0] as i32;
            let mut s = st.borrow_mut();
            let idx = (fd - 3) as usize;
            if fd < 3 || idx >= s.sd_fds.len() || s.sd_fds[idx].is_none() {
                return HookAction::Return(Some(-1i32 as u32));
            }
            if let Some((key, buf)) = s.sd_fds[idx].take().and_then(|f| f.wr) {
                let data: Rc<[u8]> = Rc::from(buf);
                match s.sd_files.iter_mut().find(|(k, _)| k == &key) {
                    Some(e) => e.1 = data,
                    None => s.sd_files.push((key, data)),
                }
            }
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.mdf_read, move |c| {
            let fd = c.r[0] as i32;
            let dst = c.r[1];
            let req = c.r[2] as usize;
            let got_va = c.r[3];
            if !out_in_sdram(c, got_va, 4, 4) {
                return HookAction::Return(Some(-22i32 as u32));
            }
            c.w32(got_va, 0);
            if req > 0 && !out_in_sdram(c, dst, req, 1) {
                return HookAction::Return(Some(-22i32 as u32));
            }
            let (data, start, n) = {
                let mut s = st.borrow_mut();
                let idx = (fd - 3) as usize;
                let Some(f) = (if fd >= 3 { s.sd_fds.get_mut(idx).and_then(Option::as_mut) } else { None }) else {
                    return HookAction::Return(Some(-9i32 as u32));
                };
                // Real silicon FAT read (DP2M 0xA00B8674..0xA00B869C): returns -501 (MDF_ERR_EOF) when cur_pos >= file_size
                if f.pos >= f.data.len() {
                    return HookAction::Return(Some(-501i32 as u32));
                }
                let avail = f.data.len() - f.pos;
                let n = req.min(avail);
                let start = f.pos;
                f.pos += n;
                (Rc::clone(&f.data), start, n)
            };
            if n > 0 {
                c.write_bytes(dst, &data[start..start + n]);
            }
            c.w32(got_va, n as u32);
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.mdf_fstat, move |c| {
            let fd = c.r[0] as i32;
            let stat_va = c.r[1];
            // Stock mdf_fstat (0xA0111563) writes fields through +0x224 (0x228 B total)
            if !out_in_sdram(c, stat_va, 0x228, 4) {
                return HookAction::Return(Some(-22i32 as u32));
            }
            let size = {
                let s = st.borrow();
                let idx = (fd - 3) as usize;
                let Some(f) = (if fd >= 3 { s.sd_fds.get(idx).and_then(Option::as_ref) } else { None }) else {
                    return HookAction::Return(Some(-9i32 as u32));
                };
                f.data.len() as u64
            };
            c.w32(stat_va + 0x210, (size >> 32) as u32);
            c.w32(stat_va + 0x214, size as u32);
            c.w32(stat_va + 0x224, 0);
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.mdf_lseek, move |c| {
            let fd = c.r[0] as i32;
            let off = c.r[1] as i32 as i64;
            let whence = c.r[2];
            let pos_va = c.r[3];
            if !out_in_sdram(c, pos_va, 4, 4) {
                return HookAction::Return(Some(-22i32 as u32));
            }
            let new_pos = {
                let mut s = st.borrow_mut();
                let idx = (fd - 3) as usize;
                let Some(f) = (if fd >= 3 { s.sd_fds.get_mut(idx).and_then(Option::as_mut) } else { None }) else {
                    return HookAction::Return(Some(-9i32 as u32));
                };
                let base: i64 = match whence {
                    0 => 0,
                    1 => f.pos as i64,
                    2 => f.data.len() as i64,
                    _ => return HookAction::Return(Some(-22i32 as u32)),
                };
                let Some(target) = base.checked_add(off).filter(|&p| p >= 0 && (p as usize) <= f.data.len()) else {
                    return HookAction::Return(Some(-22i32 as u32));
                };
                f.pos = target as usize;
                f.pos as u32
            };
            c.w32(pos_va, new_pos);
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.mdf_remove, move |c| {
            let Some(raw_path) = read_cstr_sdram(c, c.r[0], 128) else {
                return HookAction::Return(Some(-22i32 as u32));
            };
            let key = normalize_sd_name(&raw_path);
            let mut s = st.borrow_mut();
            let before = s.sd_files.len();
            s.sd_files.retain(|(k, _)| k != &key);
            let removed = s.sd_files.len() != before;
            HookAction::Return(Some(if removed { 0 } else { -2i32 as u32 }))
        });
    }
}

const E_PAR: u32 = -17i32 as u32;
const E_NOMEM: u32 = -33i32 as u32;
const E_OBJ: u32 = -41i32 as u32;
const E_RLWAI: u32 = -49i32 as u32;
const E_TMOUT: u32 = -50i32 as u32;

fn out_in_sdram(c: &Cpu, addr: u32, size: usize, align: u32) -> bool {
    addr.is_multiple_of(align)
        && addr.checked_sub(SDRAM_BASE).is_some_and(|off| off as usize <= c.sdram().len() - size)
}

fn install_kernel_hooks(cpu: &mut Cpu, hw: &Rc<RefCell<HwState>>, sm: &'static StockMap) {
    const FIXED_BLOCK_SIZE: u32 = 256;
    for (va, fixed) in [(sm.get_mpf, true), (sm.pget_mpf, true), (sm.tget_mpf, true), (sm.get_mpl, false), (sm.pget_mpl, false)] {
        let st = Rc::clone(hw);
        cpu.add_hook(va, move |c| {
            let out = c.r[if fixed { 1 } else { 2 }];
            if !out_in_sdram(c, out, 4, 4) {
                return HookAction::Return(Some(E_PAR));
            }
            let Some(size) = (if fixed { Some(FIXED_BLOCK_SIZE) } else { heap_size(c.r[1]) }) else {
                return HookAction::Return(Some(E_NOMEM));
            };
            let ptr = heap_alloc(&mut st.borrow_mut(), size, false);
            if ptr == 0 {
                return HookAction::Return(Some(E_NOMEM));
            }
            c.fill_bytes(ptr, 0, size as usize);
            c.w32(out, ptr);
            HookAction::Return(Some(0))
        });
    }
    for va in [sm.rel_mpf, sm.rel_mpl] {
        let st = Rc::clone(hw);
        cpu.add_hook(va, move |c| {
            heap_free(&mut st.borrow_mut(), c.r[1]);
            HookAction::Return(Some(0))
        });
    }
    // 0xA0071A3C and 0xA00722A0: no waiters; both report the simulator's shared heap
    for (va, fixed) in [(sm.ref_mpf, true), (sm.ref_mpl, false)] {
        let st = Rc::clone(hw);
        cpu.add_hook(va, move |c| {
            let out = c.r[1];
            if !out_in_sdram(c, out, if fixed { 8 } else { 12 }, 4) {
                return HookAction::Return(Some(E_PAR));
            }
            let s = st.borrow();
            let lo = HEAP_LO.end.saturating_sub(s.heap_bump);
            let hi = HEAP_HI.end - s.heap_bump.max(HEAP_HI.start);
            c.w16(out, 0);
            if fixed {
                let reusable = s.free_list.iter().filter(|b| (FIXED_BLOCK_SIZE..=FIXED_BLOCK_SIZE * 2).contains(&b.cap)).count() as u32;
                c.w32(out + 4, lo / FIXED_BLOCK_SIZE + hi / FIXED_BLOCK_SIZE + reusable);
            } else {
                c.w32(out + 4, lo + hi + s.free_list.iter().map(|b| b.cap).sum::<u32>());
                c.w32(out + 8, s.free_list.iter().map(|b| b.cap).fold(lo.max(hi), u32::max));
            }
            HookAction::Return(Some(0))
        });
    }
    // 0xA0072Bxx..0xA00749xx status packets store a halfword and a word, not two words
    for va in [sm.ref_flg, sm.ref_mbx, sm.ref_sem, sm.ref_alm, sm.ref_cyc] {
        cpu.add_hook(va, |c| {
            let out = c.r[1];
            if !out_in_sdram(c, out, 8, 4) {
                return HookAction::Return(Some(E_PAR));
            }
            c.w16(out, 0);
            c.w32(out + 4, 0);
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.get_tid, move |c| {
            let out = c.r[0];
            if !out_in_sdram(c, out, 2, 2) {
                return HookAction::Return(Some(E_PAR));
            }
            c.w16(out, st.borrow().sim_tid);
            HookAction::Return(Some(0))
        });
    }
    cpu.add_hook(sm.ref_sys, |c| {
        let out = c.r[0];
        if !out_in_sdram(c, out, 2, 2) {
            return HookAction::Return(Some(E_PAR));
        }
        c.w16(out, 0);
        HookAction::Return(Some(0))
    });
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.get_tim, move |c| {
            let out = c.r[0];
            // stock 0xA0074614 uses ARMv5TE strd, which faults if out is not 8B-aligned
            if !out_in_sdram(c, out, 8, 8) {
                return HookAction::Return(Some(E_PAR));
            }
            let ms = {
                let mut s = st.borrow_mut();
                s.sim_ms = s.sim_ms.wrapping_add(1);
                s.sim_ms
            };
            let hi = (ms >> 32) as u32;
            let lo = ms as u32;
            c.w32(out, hi);
            c.w32(out + 4, lo);
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.dly_tsk, move |c| {
            let dly = c.r[0] as u64;
            let step;
            let mut cb;
            {
                let mut s = st.borrow_mut();
                s.sim_ms = s.sim_ms.wrapping_add(dly.max(1));
                step = s.sleep_calls;
                s.sleep_calls += 1;
                cb = s.sleep_hook.take();
            }
            if let Some(ref mut f) = cb {
                let mut s = st.borrow_mut();
                f(c, &mut s, step);
            }
            if cb.is_some() {
                let mut s = st.borrow_mut();
                if s.sleep_hook.is_none() {
                    s.sleep_hook = cb;
                }
            }
            HookAction::Return(Some(0))
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.prcv_mbx, move |c| {
            let mbxid = c.r[0];
            let out = c.r[1];
            if mbxid == 0 || !out_in_sdram(c, out, 4, 4) {
                return HookAction::Return(Some(E_PAR));
            }
            if mbxid == 0x11
                && let Some(pkt) = st.borrow_mut().mbx_packets.pop_front()
            {
                c.w32(out, pkt);
                HookAction::Return(Some(0))
            } else {
                HookAction::Return(Some(E_TMOUT))
            }
        });
    }
    {
        let st = Rc::clone(hw);
        cpu.add_hook(sm.snd_mbx, move |c| {
            let mbxid = c.r[0];
            let pkt = c.r[1];
            if mbxid == 0 || !out_in_sdram(c, pkt, 16, 4) {
                return HookAction::Return(Some(E_PAR));
            }
            if mbxid == 0x11 {
                st.borrow_mut().mbx_packets.push_back(pkt);
            }
            HookAction::Return(Some(0))
        });
    }
    cpu.add_hook(sm.ref_tsk, |c| {
        let out = c.r[1];
        if !out_in_sdram(c, out, 0x24, 4) {
            return HookAction::Return(Some(E_PAR));
        }
        // T_RTSK starts with a 16-bit tskstat (0xA0075374)
        c.fill_bytes(out, 0, 0x24);
        c.w16(out, 0x10); // TTS_DMT
        HookAction::Return(Some(0))
    });
    cpu.stub(sm.get_pri, Some(E_OBJ)); // 0xA0075294 rejects dormant tasks
    // Without a scheduler, release indefinite waits instead of returning success without data
    for va in [sm.wai_flg, sm.rcv_mbx] {
        cpu.stub(va, Some(E_RLWAI));
    }
    for va in [sm.pol_flg, sm.trcv_mbx, sm.sta_cyc, sm.stp_cyc] {
        cpu.stub(va, Some(E_TMOUT));
    }
}

fn populate_exif_ext(c: &mut Cpu, exif_ext: u32, idx: usize) {
    let e = (exif_ext - SDRAM_BASE) as usize;
    c.sdram_mut()[e..e + 0x44].fill(0);
    c.w32(exif_ext + 8, 2);
    c.w8(exif_ext + 0x1C, 1);
    c.w8(exif_ext + 0x39, 4);
    c.w8(exif_ext + 0x3A, 18);
    c.w8(exif_ext + 0x3B, 12);
    c.w8(exif_ext + 0x3C, (idx / 60) as u8);
    c.w8(exif_ext + 0x3D, (idx % 60) as u8);
    c.w16(exif_ext + 0x3E, 2026);
}

fn populate_exif_main(c: &mut Cpu, base: u32, fnum: u16, cap: &CaptureFrame, model: CameraModel) {
    let off = (base - SDRAM_BASE) as usize;
    c.sdram_mut()[off..off + 0x188].fill(0);
    c.w16(base + 0x02, 100); // DCF directory number (100SIGMA -> 100-xxxx)
    c.w16(base + 0x04, fnum);
    c.w8(base + 0x10, 0); // Unprotected
    c.w8(base + 0x1C, 1); // Orientation: horizontal normal
    c.w16(base + 0x1E, cap.width);
    c.w16(base + 0x20, cap.height);
    c.w16(base + 0x22, cap.iso);
    c.w16(base + 0x24, 5); // Evaluative metering
    c.w32(base + 0x28, cap.tv_num);
    c.w32(base + 0x2C, cap.tv_den);
    c.w32(base + 0x30, cap.av_num);
    c.w32(base + 0x34, cap.av_den);
    c.w16(base + 0x38, 1); // rational EV comp at +0x170/+0x174
    c.w16(base + 0x3A, cap.expo_prog as u16);
    c.w16(base + 0x3E, 0); // Flash off
    c.w16(base + 0x48, 2026);
    c.w8(base + 0x4A, 4);
    c.w8(base + 0x4B, 18);
    c.w8(base + 0x4C, 12);
    c.w8(base + 0x4D, (fnum / 60) as u8);
    c.w8(base + 0x4E, (fnum % 60) as u8);
    c.write_bytes(base + 0x5C, b"SIGMA\0");
    let mut model_buf = model.model_name().as_bytes().to_vec();
    model_buf.push(0);
    c.write_bytes(base + 0x68, &model_buf);
    c.w32(base + 0x90, cap.ev_steps as u32);
    c.w32(base + 0x94, 3);
    c.w8(base + 0x112, cap.wb);
    c.w8(base + 0x113, 1); // AF
    let (fl_str, fl_mm): (&[u8], f64) = match model {
        CameraModel::Dp1m => (b"19\0", 19.0),
        CameraModel::Dp2m => (b"30\0", 30.0),
        CameraModel::Dp3m => (b"50\0", 50.0),
    };
    c.write_bytes(base + 0x114, fl_str);
    c.w8(base + 0x124, 3); // FINE
    write_f64_be(c, base + 0x128, ((cap.sharp as f64) - 5.0) * 0.2);
    write_f64_be(c, base + 0x130, ((cap.contrast as f64) - 5.0) * 0.2);
    write_f64_be(c, base + 0x138, ((cap.sat as f64) - 5.0) * 0.2);
    c.w8(base + 0x140, 1); // JPEG
    c.w8(base + 0x143, 3); // Single drive
    c.w8(base + 0x156, cap.cs.saturating_sub(1));
    c.w8(base + 0x157, cap.decoded_cm);
    write_f64_be(c, base + 0x160, fl_mm);
    c.w32(base + 0x170, cap.ev_steps as u32);
    c.w32(base + 0x174, 3);
    c.w16(base + 0x17C, 292);
    c.w16(base + 0x17E, 193);
    c.w16(base + 0x180, 56);
    c.w16(base + 0x182, 38);
    c.w32(base + 0x184, 4_820_000);
}

fn write_f64_be(c: &mut Cpu, va: u32, val: f64) {
    let bits = val.to_bits();
    c.w32(va, (bits >> 32) as u32);
    c.w32(va + 4, bits as u32);
}

pub(crate) fn clear_yuv420_buf(sdram: &mut [u8], vbuf_va: u32) {
    if vbuf_va < SDRAM_BASE {
        return;
    }
    let y_off = (vbuf_va - SDRAM_BASE) as usize;
    let cb_off = y_off + PB_PLANE_Y_LEN;
    let end = cb_off + PB_PLANE_C_LEN * 2;
    if end <= sdram.len() {
        sdram[y_off..cb_off].fill(0);
        sdram[cb_off..end].fill(128);
    }
}

fn dma_copy_2d(
    cpu: &mut Cpu,
    src: u32,
    src_stride: u32,
    dst: u32,
    dst_stride: u32,
    w_bytes: usize,
    rows: u32,
) {
    if src < SDRAM_BASE || dst < SDRAM_BASE || w_bytes == 0 || rows == 0 || rows > 4096 {
        return;
    }
    for r in 0..rows {
        if let (Some(s_va), Some(d_va)) = (
            src.checked_add(r.saturating_mul(src_stride)),
            dst.checked_add(r.saturating_mul(dst_stride)),
        ) {
            cpu.copy_within_bytes(d_va, s_va, w_bytes);
        }
    }
}

fn heap_size(size: u32) -> Option<u32> {
    size.checked_add(15).map(|n| (n & !15).max(16))
}

fn heap_free(st: &mut HwState, ptr: u32) {
    if let Some(pos) = st.alloc_caps.iter().position(|&(va, _, _)| va == ptr) {
        let (va, cap, _) = st.alloc_caps.swap_remove(pos);
        st.free_list.push(HeapBlock { va, cap });
    }
}

fn heap_alloc(st: &mut HwState, sz: u32, is_c_heap: bool) -> u32 {
    if let Some(pos) = st
        .free_list
        .iter()
        .position(|b| b.cap >= sz && b.cap <= sz.saturating_mul(2))
    {
        let blk = st.free_list.swap_remove(pos);
        st.alloc_caps.push((blk.va, blk.cap, is_c_heap));
        return blk.va;
    }
    let mut base = st.heap_bump;
    if (base < HEAP_LO.end && base.checked_add(sz).is_none_or(|end| end > HEAP_LO.end))
        || (HEAP_LO.end..HEAP_HI.start).contains(&base)
    {
        // skip payload .bss (0xA1C00000..0xA1E00000) and LCD/PB/LV planes (0xA2130000..0xA2B00000)
        base = HEAP_HI.start;
    }
    let Some(next) = base.checked_add(sz) else {
        return 0;
    };
    if next > HEAP_HI.end {
        return 0;
    }
    st.heap_bump = next;
    st.alloc_caps.push((base, sz, is_c_heap));
    base
}

/// stock `rec_open`, `rec_init`, `rec_ctrl_common`, `rec_ctrl_edge_out`, `rec_set_lut_tbl`, `rec_start_sync`, `rec_close`
pub(crate) type ImRecFns = [u32; 7];

// mode 7 Edge_Out: bias + (sum(kern * Y) >> 9) with kern[5] scaled by 4; 9 is the closest power of two to the
// live DP2M w=192 window-edge slice (+10/+43/+7/-19/-21 vs 2c-L-R of 12/25/12/-18/-22 on one captured row)
pub(crate) const REC_EDGE_SHIFT: u32 = 9;
pub(crate) const REC_OPT_LUT: u16 = 0x4000;
/// `stock_rec_open` result when its `pol_sem` on REC0ch times out (Playback/QV owner)
pub(crate) const REC_E_BUSY: u32 = 0x0C00_0011;
pub(crate) const REC_E_PARAM: u32 = 0x0C00_0099;

pub(crate) fn im_rec_fns(model: CameraModel) -> ImRecFns {
    match model {
        CameraModel::Dp1m => [0xA00A_A45C, 0xA00A_A4D8, 0xA00A_A518, 0xA00A_AA24, 0xA00A_AD74, 0xA00A_B148, 0xA00A_B24C],
        CameraModel::Dp2m => [0xA00A_A248, 0xA00A_A2C4, 0xA00A_A304, 0xA00A_A810, 0xA00A_AB60, 0xA00A_AF34, 0xA00A_B038],
        CameraModel::Dp3m => [0xA00A_A764, 0xA00A_A7E0, 0xA00A_A820, 0xA00A_AD2C, 0xA00A_B07C, 0xA00A_B450, 0xA00A_B554],
    }
}

/// Im_REC0 (`0x600B_0000`) channel 0 state behind the stock driver entry points
pub(crate) struct ImRec {
    pub open: bool,
    pub busy_inject: bool,
    pub cmn: [u8; 32],
    pub eo: [u8; 52],
    pub lut0: [u8; 256],
    pub lut_loaded: bool,
    pub runs: u32,
    pub opens: u32,
    pub closes: u32,
    pub rejects: u32,
}

impl Default for ImRec {
    fn default() -> Self {
        Self {
            open: false,
            busy_inject: false,
            cmn: [0; 32],
            eo: [0; 52],
            lut0: [0; 256],
            lut_loaded: false,
            runs: 0,
            opens: 0,
            closes: 0,
            rejects: 0,
        }
    }
}

fn be16(b: &[u8], o: usize) -> u16 {
    u16::from_be_bytes([b[o], b[o + 1]])
}

fn be32(b: &[u8], o: usize) -> u32 {
    u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

impl ImRec {
    /// 10-bit two's complement coefficient at `kern[i]`
    pub fn kern(&self, i: usize) -> i32 {
        let v = i32::from(be16(&self.eo, 2 * i) & 0x3FF);
        if v >= 512 { v - 1024 } else { v }
    }

    /// pre-LUT Edge_Out value of 3x3 window `win` (rows top to bottom)
    pub fn edge(&self, win: [[u8; 3]; 3]) -> u8 {
        let mut acc = 0i32;
        for (dy, row) in win.iter().enumerate() {
            for (dx, &v) in row.iter().enumerate() {
                let k = if dy == 1 && dx == 1 { 4 * self.kern(5) } else { self.kern(dy * 4 + dx) };
                acc += k * i32::from(v);
            }
        }
        (i32::from(be16(&self.eo, 48)) + (acc >> REC_EDGE_SHIFT)).clamp(0, 255) as u8
    }

    // only the 640x212 1-plane 8-bit Edge_Out + LUT setup that hud.c programs is modelled; anything else is rejected
    fn start_sync(&self, c: &mut Cpu) -> bool {
        let (cm, eo) = (&self.cmn, &self.eo);
        let (opt, w, h) = (be16(cm, 4), be16(cm, 14) as usize, be16(cm, 16) as usize);
        let (sp, dp) = (be16(cm, 18) as usize, be16(cm, 22) as usize);
        let (src, dst) = (be32(eo, 32) | 0x8000_0000, be32(eo, 36) | 0x8000_0000);
        let ok = self.open
            && (cm[0], cm[1], cm[2]) == (7, 2, 0)
            && (w, h, sp, dp) == (640, 212, 1280, 640)
            && (opt & REC_OPT_LUT == 0 || self.lut_loaded)
            && out_in_sdram(c, src, (h - 1) * sp + w, 16)
            && out_in_sdram(c, dst, h * dp, 16);
        if !ok {
            return false;
        }
        let mut y = vec![0u8; (h - 1) * sp + w];
        c.read_bytes(src, &mut y);
        let bias = be16(eo, 48).min(255) as u8;
        let mut out = vec![bias; h * dp];
        for r in 1..h - 1 {
            for x in 1..w - 1 {
                let win = [-1isize, 0, 1].map(|dy| {
                    let o = (r as isize + dy) as usize * sp + x;
                    [y[o - 1], y[o], y[o + 1]]
                });
                out[r * dp + x] = self.edge(win);
            }
        }
        if opt & REC_OPT_LUT != 0 {
            for v in &mut out {
                *v = self.lut0[*v as usize];
            }
        }
        c.write_bytes(dst, &out);
        true
    }
}

pub(crate) fn install_im_rec(cpu: &mut Cpu, fns: &ImRecFns) -> Rc<RefCell<ImRec>> {
    let st = Rc::new(RefCell::new(ImRec::default()));
    let [open, init, common, edge_out, lut, start, close] = *fns;
    let hook = |cpu: &mut Cpu, va: u32, f: fn(&mut ImRec, &mut Cpu) -> u32| {
        let st = Rc::clone(&st);
        cpu.add_hook(va, move |c| {
            let ret = if c.r[0] == 0 { f(&mut st.borrow_mut(), c) } else { REC_E_PARAM };
            HookAction::Return(Some(ret))
        });
    };
    hook(cpu, open, |s, _| {
        if s.busy_inject || s.open {
            return REC_E_BUSY;
        }
        s.open = true;
        s.opens += 1;
        0
    });
    hook(cpu, init, |s, _| {
        if !s.open {
            return REC_E_PARAM;
        }
        s.cmn = [0; 32];
        s.eo = [0; 52];
        s.lut_loaded = false;
        0
    });
    hook(cpu, common, |s, c| {
        if !s.open || !out_in_sdram(c, c.r[1], 32, 4) {
            return REC_E_PARAM;
        }
        c.read_bytes(c.r[1], &mut s.cmn);
        0
    });
    hook(cpu, edge_out, |s, c| {
        if !s.open || !out_in_sdram(c, c.r[1], 52, 4) {
            return REC_E_PARAM;
        }
        c.read_bytes(c.r[1], &mut s.eo);
        0
    });
    hook(cpu, lut, |s, c| {
        if !s.open || !out_in_sdram(c, c.r[1], 16, 4) {
            return REC_E_PARAM;
        }
        let t0 = c.r32_be(c.r[1]);
        if t0 != 0 {
            if !out_in_sdram(c, t0, 256, 1) {
                return REC_E_PARAM;
            }
            c.read_bytes(t0, &mut s.lut0);
            s.lut_loaded = true;
        }
        0
    });
    hook(cpu, start, |s, c| {
        if s.start_sync(c) {
            s.runs += 1;
            0
        } else {
            s.rejects += 1;
            REC_E_PARAM
        }
    });
    hook(cpu, close, |s, _| {
        if !s.open {
            return REC_E_PARAM;
        }
        s.open = false;
        s.closes += 1;
        0
    });
    st
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::CALL_SP;

    #[test]
    fn kernel_hooks_write_stock_out_parameters() {
        for model in [CameraModel::Dp1m, CameraModel::Dp2m, CameraModel::Dp3m] {
        let sm = model.stock();
        let mut c = Cpu::new();
        let hw = Rc::new(RefCell::new(HwState::new(&[0; 1024])));
        install_kernel_hooks(&mut c, &hw, sm);
        let out = SCRATCH_VA;
        let call = |c: &mut Cpu, va, args: &[u32]| {
            c.fill_bytes(out, 0xA5, 0x28);
            c.call(va, args, &[], CALL_SP, 16).unwrap().0
        };
        for (va, args, block_size) in [
            (sm.get_mpf, [1, out, 0, 0], 256),
            (sm.pget_mpf, [1, out, 0, 0], 256),
            (sm.tget_mpf, [1, out, 1, 0], 256),
            (sm.get_mpl, [1, 31, out, 0], 32),
            (sm.pget_mpl, [1, 31, out, 0], 32),
        ] {
            let base = hw.borrow().heap_bump;
            c.fill_bytes(base, 0xA5, block_size + 1);
            assert_eq!(call(&mut c, va, &args), 0, "{va:#x}");
            assert_eq!(c.r32_be(out), base);
            assert_eq!(c.r32_be(out + 4), 0xA5A5_A5A5);
            let offset = (base - SDRAM_BASE) as usize;
            assert!(c.sdram()[offset..offset + block_size].iter().all(|&v| v == 0));
            assert_eq!(c.r8(base + block_size as u32), 0xA5);
        }
        let bump = hw.borrow().heap_bump;
        for (va, words) in [
            (sm.ref_mpf, [(HEAP_LO.end - bump + HEAP_HI.end - HEAP_HI.start) / 256, 0xA5A5_A5A5]),
            (sm.ref_mpl, [HEAP_LO.end - bump + HEAP_HI.end - HEAP_HI.start, HEAP_HI.end - HEAP_HI.start]),
            (sm.ref_flg, [0, 0xA5A5_A5A5]),
            (sm.ref_mbx, [0, 0xA5A5_A5A5]),
            (sm.ref_sem, [0, 0xA5A5_A5A5]),
            (sm.ref_alm, [0, 0xA5A5_A5A5]),
            (sm.ref_cyc, [0, 0xA5A5_A5A5]),
        ] {
            assert_eq!(call(&mut c, va, &[1, out, 0x1234]), 0, "{va:#x}");
            assert_eq!(c.r32_be(out), 0x0000_A5A5);
            assert_eq!([c.r32_be(out + 4), c.r32_be(out + 8)], words);
        }
        for va in [sm.get_tid, sm.ref_sys] {
            assert_eq!(call(&mut c, va, &[out]), 0, "{va:#x}");
            assert_eq!(c.r32_be(out), 0x0000_A5A5);
        }
        assert_eq!(call(&mut c, sm.ref_tsk, &[1, out]), 0);
        assert_eq!(c.r32_be(out), 0x0010_0000);
        for off in (4..0x24).step_by(4) {
            assert_eq!(c.r32_be(out + off), 0);
        }
        assert_eq!(c.r32_be(out + 0x24), 0xA5A5_A5A5);
        let ram_end = SDRAM_BASE + c.sdram().len() as u32;
        assert_eq!(call(&mut c, sm.get_mpf, &[1, ram_end]), E_PAR);
        assert_eq!(call(&mut c, sm.ref_tsk, &[1, ram_end - 4]), E_PAR);
        assert_eq!(hw.borrow().heap_bump, bump);
        for (va, error) in [(sm.get_pri, E_OBJ), (sm.prcv_mbx, E_TMOUT), (sm.rcv_mbx, E_RLWAI), (sm.trcv_mbx, E_TMOUT), (sm.pol_flg, E_TMOUT), (sm.wai_flg, E_RLWAI)] {
            assert_eq!(call(&mut c, va, &[1, out, 0, out]), error);
            assert_eq!(c.r32_be(out), 0xA5A5_A5A5);
        }
        let pkt = SCRATCH_VA + 0x100;
        assert_eq!(call(&mut c, sm.snd_mbx, &[0x11, pkt]), 0);
        assert_eq!(call(&mut c, sm.prcv_mbx, &[1, out]), E_TMOUT);
        assert_eq!(call(&mut c, sm.prcv_mbx, &[0x11, out]), 0);
        assert_eq!(c.r32_be(out), pkt);
        }
    }

    #[test]
    fn im_rec_edge_out_lut_and_channel_contract() {
        let fns: ImRecFns = std::array::from_fn(|i| 0xA010_0000 + 0x40 * i as u32);
        let [open, init, common, edge_out, lut, start, close] = fns;
        let mut c = Cpu::new();
        let rec = install_im_rec(&mut c, &fns);
        let call = |c: &mut Cpu, va: u32, args: &[u32]| c.call(va, args, &[], CALL_SP, 16).unwrap().0;
        let (y_va, dst, cmn_va, eo_va, tbl_va, lut_va) =
            (0xA240_0000u32, 0xA250_0000u32, SCRATCH_VA, SCRATCH_VA + 0x40, SCRATCH_VA + 0x80, SCRATCH_VA + 0x100);
        // vertical step of height 9 at x = 320, rows identical
        let mut y = vec![80u8; 640 * 424];
        for row in y.chunks_mut(640) {
            row[320..].fill(89);
        }
        c.write_bytes(y_va, &y);
        let mut cmn = [0u8; 32];
        cmn[..3].copy_from_slice(&[7, 2, 0]);
        for (o, v) in [(4, 0x4000u16), (10, 0x1000), (12, 0x1000), (14, 640), (16, 212), (18, 1280), (22, 640)] {
            cmn[o..o + 2].copy_from_slice(&v.to_be_bytes());
        }
        c.write_bytes(cmn_va, &cmn);
        let mut eo = [0u8; 52];
        for i in [0usize, 1, 2, 4, 6, 8, 9, 10] {
            eo[2 * i..2 * i + 2].copy_from_slice(&0x0340u16.to_be_bytes());
        }
        eo[10..12].copy_from_slice(&384u16.to_be_bytes());
        eo[32..36].copy_from_slice(&(y_va & 0x7FFF_FFFF).to_be_bytes());
        eo[36..40].copy_from_slice(&(dst & 0x7FFF_FFFF).to_be_bytes());
        eo[48..50].copy_from_slice(&0x80u16.to_be_bytes());
        c.write_bytes(eo_va, &eo);
        let lut0: Vec<u8> = (0..256u32).map(|i| if i.abs_diff(128) >= 7 { 0xFF } else { 0 }).collect();
        c.write_bytes(lut_va, &lut0);
        c.write_bytes(tbl_va, &[lut_va.to_be_bytes(), [0; 4], [0; 4], [0; 4]].concat());

        assert_eq!(call(&mut c, open, &[1, 0]), REC_E_PARAM);
        assert_eq!(call(&mut c, open, &[0, 0]), 0);
        assert_eq!(call(&mut c, open, &[0, 0]), REC_E_BUSY);
        assert_eq!(call(&mut c, init, &[0]), 0);
        assert_eq!(call(&mut c, common, &[0, cmn_va]), 0);
        assert_eq!(call(&mut c, edge_out, &[0, eo_va]), 0);
        assert_eq!(call(&mut c, start, &[0]), REC_E_PARAM, "LUT enabled but not uploaded since init");
        assert_eq!(call(&mut c, lut, &[0, tbl_va]), 0);
        assert_eq!(call(&mut c, start, &[0]), 0);
        assert_eq!(call(&mut c, close, &[0]), 0);
        assert_eq!(call(&mut c, close, &[0]), REC_E_PARAM);
        let s = rec.borrow();
        assert_eq!((s.opens, s.closes, s.runs, s.rejects), (1, 1, 1, 1));
        // 1536c - 192 * 8 neighbours: -576 * 9 >> 9 = -11 left of the step, +576 * 9 >> 9 = +10 right of it
        assert_eq!(s.edge([[80, 80, 89]; 3]), 128 - 11);
        assert_eq!(s.edge([[80, 89, 89]; 3]), 128 + 10);
        assert_eq!(s.edge([[200; 3]; 3]), 128);
        let mut out = vec![0u8; 640 * 212];
        c.read_bytes(dst, &mut out);
        for (r, row) in out.chunks(640).enumerate() {
            for (x, &v) in row.iter().enumerate() {
                let want = if r == 0 || r == 211 || x == 0 || x == 639 { lut0[128] } else if x == 319 || x == 320 { 0xFF } else { 0 };
                assert_eq!(v, want, "mask ({x}, {r})");
            }
        }
        drop(s);
        rec.borrow_mut().busy_inject = true;
        assert_eq!(call(&mut c, open, &[0, 0]), REC_E_BUSY);
        assert!(!rec.borrow().open);
    }

    #[test]
    fn im_rec_fns_match_model_stock_syms_order() {
        for model in [CameraModel::Dp1m, CameraModel::Dp2m, CameraModel::Dp3m] {
            let f = im_rec_fns(model);
            assert!(f.windows(2).all(|p| p[0] < p[1]) && f.iter().all(|&v| v.is_multiple_of(4)), "{model:?}");
            assert!(f.iter().all(|&v| v >= UITRON.1 && v < 0xA00B_8000));
        }
    }
    #[test]
    fn bump_allocator_clears_dp3m_bss_and_skips_payload_bss_on_exact_end() {
        let mut st = HwState::new(&[0; 1024]);
        let first = heap_alloc(&mut st, 64, false);
        assert!(first >= 0xA0A3_0000, "first alloc {first:#x} must clear DP3M stock .bss");
        // fill HEAP_LO right up to HEAP_LO.end exactly, then allocate again
        st.heap_bump = HEAP_LO.end - 64;
        let edge = heap_alloc(&mut st, 64, false);
        assert_eq!(edge, HEAP_LO.end - 64);
        assert_eq!(st.heap_bump, HEAP_LO.end);
        let after_edge = heap_alloc(&mut st, 64, false);
        assert_eq!(after_edge, HEAP_HI.start, "must jump to HEAP_HI and never alias payload .bss at 0xA1C00000");
        // exhaustion returns 0 without advancing past HEAP_HI.end
        st.heap_bump = HEAP_HI.end - 32;
        assert_eq!(heap_alloc(&mut st, 64, false), 0);
    }
}
