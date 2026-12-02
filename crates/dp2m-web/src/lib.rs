//! zero-dependency `wasm32-unknown-unknown` C-ABI bindings for `dp2m-emu::sim`

use std::cell::RefCell;
use std::slice;

use dp2m_emu::image::CameraModel;
use dp2m_emu::sim::{Camera, Key};

// model-invariant NVRAM offsets from `StockMap::nv_block` (mirrors `firmware/m6m/dp2m.h`)
const NV_OFF_COLOR_PAPER: u32 = 0x04;
const NV_OFF_ENGINE: u32 = 0x05;
const NV_OFF_FILL: u32 = 0x06;
const NV_OFF_MINSHUTTER: u32 = 0x07;
const NV_OFF_PEAKCOL: u32 = 0x08;
const NV_OFF_GRAIN: u32 = 0x09;
const NV_OFF_HALATION: u32 = 0x0A;
const NV_OFF_BW_PAPER: u32 = 0x0B;
const NV_OFF_LUT_SLOT: u32 = 0x0C;
const NV_OFF_PEAKSENS: u32 = 0x0D;
const NV_OFF_ZEBRALVL: u32 = 0x0E;
const NV_OFF_SAVED_CROP: u32 = 0x0F;
const NV_OFF_CM_EFFECT: u32 = 0x10;
const NV_OFF_DUOTONE_PAL: u32 = 0x11;
const NV_OFF_EXTRA_FX: u32 = 0x13;

const EXTRA_FX_MAX: u8 = 0x13;
const DIFFUSION_MAX: u32 = 3;
const QUARTZ_DATE_MAX: u32 = 4;

thread_local! {
    static CAM: RefCell<Option<Camera>> = const { RefCell::new(None) };
}

fn model_code(model: CameraModel) -> u32 {
    match model {
        CameraModel::Dp1m => 1,
        CameraModel::Dp2m => 2,
        CameraModel::Dp3m => 3,
    }
}

fn extra_fx_sanitize(raw: u8) -> u8 {
    if raw <= EXTRA_FX_MAX { raw } else { 0 }
}

fn pack_diffusion(raw: u8, val: u32) -> u8 {
    let cur = extra_fx_sanitize(raw);
    let clamped = val.min(DIFFUSION_MAX) as u8;
    (cur & 0x1C) | clamped
}

fn pack_quartz_date(raw: u8, val: u32) -> u8 {
    let cur = extra_fx_sanitize(raw);
    let clamped = if val <= QUARTZ_DATE_MAX { val as u8 } else { 0 };
    (cur & 0x03) | (clamped << 2)
}

fn nv_get(off: u32, max: u8) -> u32 {
    CAM.with(|slot| {
        slot.borrow().as_ref().map_or(0, |c| {
            let v = c.cpu().r8(c.stock().nv_block + off);
            if v <= max { u32::from(v) } else { 0 }
        })
    })
}

fn nv_set(off: u32, val: u32, max: u8) {
    let clamped = if val <= u32::from(max) { val as u8 } else { 0 };
    CAM.with(|slot| {
        if let Some(c) = slot.borrow_mut().as_mut() {
            let va = c.stock().nv_block + off;
            c.write_u8(va, clamped);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return core::ptr::null_mut();
    }
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    core::mem::forget(buf);
    ptr
}

/// # Safety
/// `ptr` and `cap` must match a prior `wasm_alloc(cap)` call
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wasm_free(ptr: *mut u8, cap: usize) {
    if !ptr.is_null() && cap > 0 {
        drop(unsafe { Vec::from_raw_parts(ptr, 0, cap) });
    }
}

/// # Safety
/// `c78_ptr..+c78_len` and `firm_ptr..+firm_len` must be valid byte slices in linear memory
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cam_boot_split(
    c78_ptr: *const u8,
    c78_len: usize,
    firm_ptr: *const u8,
    firm_len: usize,
) -> u32 {
    if c78_ptr.is_null() || firm_ptr.is_null() {
        return 0;
    }
    let c78 = unsafe { slice::from_raw_parts(c78_ptr, c78_len) };
    let firm = unsafe { slice::from_raw_parts(firm_ptr, firm_len) };
    match Camera::new(c78, firm) {
        Ok(cam) => {
            CAM.with(|slot| *slot.borrow_mut() = Some(cam));
            1
        }
        Err(_) => 0,
    }
}

/// # Safety
/// `pkg_ptr..+pkg_len` must be a valid byte slice in linear memory
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cam_boot_pkg(pkg_ptr: *const u8, pkg_len: usize) -> u32 {
    if pkg_ptr.is_null() {
        return 0;
    }
    let pkg = unsafe { slice::from_raw_parts(pkg_ptr, pkg_len) };
    match Camera::from_package(pkg) {
        Ok(cam) => {
            CAM.with(|slot| *slot.borrow_mut() = Some(cam));
            1
        }
        Err(_) => 0,
    }
}

/// returns active camera model: 0 = unbooted, 1 = DP1M, 2 = DP2M, 3 = DP3M
#[unsafe(no_mangle)]
pub extern "C" fn cam_model() -> u32 {
    CAM.with(|slot| slot.borrow().as_ref().map_or(0, |c| model_code(c.model())))
}

/// returns active camera NVRAM base virtual address (0 if unbooted)
#[unsafe(no_mangle)]
pub extern "C" fn cam_nv_base() -> u32 {
    CAM.with(|slot| slot.borrow().as_ref().map_or(0, |c| c.stock().nv_block))
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_press(code: u8) -> u32 {
    let Some(key) = Key::from_code(code) else { return 0 };
    CAM.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .map_or(0, |c| c.press(key).min(u32::MAX as u64) as u32)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_tick() -> u32 {
    CAM.with(|slot| slot.borrow_mut().as_mut().is_some_and(Camera::tick) as u32)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_advance_ms(ms: u32) -> u32 {
    CAM.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .map_or(0, |c| c.advance_ms(u64::from(ms)).min(u32::MAX as u64) as u32)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_tilt(ax: i8, ay: i8) {
    CAM.with(|slot| {
        if let Some(c) = slot.borrow_mut().as_mut() {
            c.set_tilt(ax, ay);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_rtc_date(year: u16, month: u8, day: u8) {
    let y = year.clamp(2000, 2127);
    let m = month.clamp(1, 12);
    let d = day.clamp(1, 31);
    CAM.with(|slot| {
        if let Some(c) = slot.borrow_mut().as_mut() {
            c.set_rtc_date(y, m, d);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_flush_nvram() {
    CAM.with(|slot| {
        if let Some(c) = slot.borrow_mut().as_mut() {
            c.flush_nvram();
        }
    });
}

/// # Safety
/// `rgba_ptr..+(w * h * 4)` must be a valid RGBA8888 buffer in linear memory
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cam_set_scene(rgba_ptr: *const u8, w: usize, h: usize) {
    let Some(len) = w.checked_mul(h).and_then(|px| px.checked_mul(4)) else {
        return;
    };
    if rgba_ptr.is_null() || len == 0 {
        return;
    }
    let rgba = unsafe { slice::from_raw_parts(rgba_ptr, len) };
    CAM.with(|slot| {
        if let Some(c) = slot.borrow_mut().as_mut() {
            c.set_scene_rgba(rgba, w, h);
        }
    });
}

/// # Safety
/// `ptr..+len` must be a valid byte slice in linear memory
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cam_set_sd_lut(lut_slot: usize, ptr: *const u8, len: usize) -> u32 {
    if ptr.is_null() || len == 0 {
        return 0;
    }
    let data = unsafe { slice::from_raw_parts(ptr, len) }.to_vec();
    CAM.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .is_some_and(|c| c.set_sd_lut(lut_slot, data)) as u32
    })
}

/// # Safety
/// `name_ptr..+name_len` and `data_ptr..+data_len` must be valid byte slices in linear memory
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cam_mount_sd_file(
    name_ptr: *const u8,
    name_len: usize,
    data_ptr: *const u8,
    data_len: usize,
) -> u32 {
    if name_ptr.is_null() || name_len == 0 || data_ptr.is_null() || data_len == 0 {
        return 0;
    }
    let Ok(name) = core::str::from_utf8(unsafe { slice::from_raw_parts(name_ptr, name_len) }) else {
        return 0;
    };
    let data = unsafe { slice::from_raw_parts(data_ptr, data_len) }.to_vec();
    CAM.with(|slot| {
        if let Some(c) = slot.borrow_mut().as_mut() {
            c.mount_sd_file(name, data);
            1
        } else {
            0
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_clear_sd_files() {
    CAM.with(|slot| {
        if let Some(c) = slot.borrow_mut().as_mut() {
            c.clear_sd_files();
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_cm(cm: u32) {
    CAM.with(|slot| {
        if let Some(c) = slot.borrow_mut().as_mut() {
            c.set_color_mode(cm);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_grid(grid: u32) {
    CAM.with(|slot| {
        if let Some(c) = slot.borrow_mut().as_mut() {
            c.set_grid_mode(grid);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_render() -> *const u8 {
    CAM.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .map_or(core::ptr::null(), |c| c.render_lcd().as_ptr())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_screen_id() -> u32 {
    CAM.with(|slot| slot.borrow_mut().as_mut().map_or(0, Camera::screen_id))
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_color_mode() -> u32 {
    CAM.with(|slot| slot.borrow_mut().as_mut().map_or(0, Camera::color_mode))
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_expo_mode() -> u32 {
    CAM.with(|slot| slot.borrow_mut().as_mut().map_or(0, Camera::expo_mode))
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_grid_mode() -> u32 {
    CAM.with(|slot| slot.borrow_mut().as_mut().map_or(0, Camera::grid_mode))
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_color_paper() -> u32 {
    nv_get(NV_OFF_COLOR_PAPER, 10)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_color_paper(val: u32) {
    nv_set(NV_OFF_COLOR_PAPER, val, 10);
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_engine() -> u32 {
    nv_get(NV_OFF_ENGINE, 1)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_engine(val: u32) {
    nv_set(NV_OFF_ENGINE, val, 1);
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_fill() -> u32 {
    nv_get(NV_OFF_FILL, 3)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_fill(val: u32) {
    nv_set(NV_OFF_FILL, val, 3);
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_min_shutter() -> u32 {
    nv_get(NV_OFF_MINSHUTTER, 6)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_min_shutter(val: u32) {
    nv_set(NV_OFF_MINSHUTTER, val, 6);
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_peak_col() -> u32 {
    nv_get(NV_OFF_PEAKCOL, 3)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_peak_col(val: u32) {
    nv_set(NV_OFF_PEAKCOL, val, 3);
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_grain() -> u32 {
    nv_get(NV_OFF_GRAIN, 4)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_grain(val: u32) {
    nv_set(NV_OFF_GRAIN, val, 4);
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_halation() -> u32 {
    nv_get(NV_OFF_HALATION, 4)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_halation(val: u32) {
    nv_set(NV_OFF_HALATION, val, 4);
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_bw_paper() -> u32 {
    nv_get(NV_OFF_BW_PAPER, 10)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_bw_paper(val: u32) {
    nv_set(NV_OFF_BW_PAPER, val, 10);
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_lut_slot() -> u32 {
    nv_get(NV_OFF_LUT_SLOT, 8)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_lut_slot(val: u32) {
    nv_set(NV_OFF_LUT_SLOT, val, 8);
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_peak_sens() -> u32 {
    nv_get(NV_OFF_PEAKSENS, 3)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_peak_sens(val: u32) {
    nv_set(NV_OFF_PEAKSENS, val, 3);
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_zebra_lvl() -> u32 {
    nv_get(NV_OFF_ZEBRALVL, 3)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_zebra_lvl(val: u32) {
    nv_set(NV_OFF_ZEBRALVL, val, 3);
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_saved_crop() -> u32 {
    nv_get(NV_OFF_SAVED_CROP, 1)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_saved_crop(val: u32) {
    nv_set(NV_OFF_SAVED_CROP, val, 1);
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_cm_effect() -> u32 {
    nv_get(NV_OFF_CM_EFFECT, 10)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_cm_effect(val: u32) {
    nv_set(NV_OFF_CM_EFFECT, val, 10);
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_duotone_pal() -> u32 {
    nv_get(NV_OFF_DUOTONE_PAL, 8)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_duotone_pal(val: u32) {
    nv_set(NV_OFF_DUOTONE_PAL, val, 8);
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_diffusion() -> u32 {
    CAM.with(|slot| {
        slot.borrow().as_ref().map_or(0, |c| {
            let raw = c.cpu().r8(c.stock().nv_block + NV_OFF_EXTRA_FX);
            u32::from(extra_fx_sanitize(raw) & 3)
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_diffusion(val: u32) {
    CAM.with(|slot| {
        if let Some(c) = slot.borrow_mut().as_mut() {
            let va = c.stock().nv_block + NV_OFF_EXTRA_FX;
            let next = pack_diffusion(c.cpu().r8(va), val);
            c.write_u8(va, next);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_quartz_date() -> u32 {
    CAM.with(|slot| {
        slot.borrow().as_ref().map_or(0, |c| {
            let raw = c.cpu().r8(c.stock().nv_block + NV_OFF_EXTRA_FX);
            u32::from((extra_fx_sanitize(raw) >> 2) & 7)
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_set_quartz_date(val: u32) {
    CAM.with(|slot| {
        if let Some(c) = slot.borrow_mut().as_mut() {
            let va = c.stock().nv_block + NV_OFF_EXTRA_FX;
            let next = pack_quartz_date(c.cpu().r8(va), val);
            c.write_u8(va, next);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_in_playback() -> u32 {
    CAM.with(|slot| slot.borrow().as_ref().is_some_and(Camera::in_playback) as u32)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_capture_count() -> u32 {
    CAM.with(|slot| slot.borrow().as_ref().map_or(0, |c| c.capture_count() as u32))
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_last_packed_cm() -> u32 {
    CAM.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|c| c.with_last_capture(|cap| u32::from(cap.packed_cm)))
            .unwrap_or(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_last_p1d() -> u32 {
    CAM.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|c| c.with_last_capture(|cap| u32::from(cap.p1d)))
            .unwrap_or(0)
    })
}

/// packs last capture dimensions as `(width << 16) | height`
#[unsafe(no_mangle)]
pub extern "C" fn cam_last_capture_dims() -> u32 {
    CAM.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|c| c.with_last_capture(|cap| (u32::from(cap.width) << 16) | u32::from(cap.height)))
            .unwrap_or(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_last_capture_iso() -> u32 {
    CAM.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|c| c.with_last_capture(|cap| u32::from(cap.iso)))
            .unwrap_or(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_last_capture_m5_insns() -> u32 {
    CAM.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|c| c.with_last_capture(|cap| cap.m5_insns.min(u32::MAX as u64) as u32))
            .unwrap_or(0)
    })
}

/// copies the last capture's `640x424` RGBA8888 preview buffer into `dst..+cap` and returns bytes copied
///
/// # Safety
/// `dst..+cap` must be a valid writable byte buffer in linear memory
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cam_copy_last_capture_rgba(dst: *mut u8, cap: usize) -> u32 {
    if dst.is_null() || cap == 0 {
        return 0;
    }
    CAM.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|c| {
                c.with_last_capture(|frame| {
                    let n = frame.rgba.len().min(cap);
                    let out = unsafe { slice::from_raw_parts_mut(dst, n) };
                    out.copy_from_slice(&frame.rgba[..n]);
                    n as u32
                })
            })
            .unwrap_or(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_r8(va: u32) -> u8 {
    CAM.with(|slot| slot.borrow().as_ref().map_or(0, |c| c.cpu().r8(va)))
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_r32(va: u32) -> u32 {
    CAM.with(|slot| slot.borrow().as_ref().map_or(0, |c| c.cpu().r32_be(va)))
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_w8(va: u32, val: u8) {
    CAM.with(|slot| {
        if let Some(c) = slot.borrow_mut().as_mut() {
            c.write_u8(va, val);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasm_alloc_free_roundtrip() {
        assert!(wasm_alloc(0).is_null());
        let ptr = wasm_alloc(128);
        assert!(!ptr.is_null());
        unsafe {
            slice::from_raw_parts_mut(ptr, 128).fill(0x5A);
            wasm_free(ptr, 128);
            wasm_free(core::ptr::null_mut(), 128);
            wasm_free(ptr, 0);
        }
    }

    #[test]
    fn model_codes_cover_merrill_lineup() {
        assert_eq!(model_code(CameraModel::Dp1m), 1);
        assert_eq!(model_code(CameraModel::Dp2m), 2);
        assert_eq!(model_code(CameraModel::Dp3m), 3);
    }

    #[test]
    fn extra_fx_bitfield_packing_matches_firmware() {
        // valid domain: diffusion 0..=3 in bits[1:0], quartz date 0..=4 in bits[4:2]
        assert_eq!(extra_fx_sanitize(0x00), 0x00);
        assert_eq!(extra_fx_sanitize(0x13), 0x13);
        assert_eq!(extra_fx_sanitize(0x14), 0x00);
        assert_eq!(extra_fx_sanitize(0xFF), 0x00);

        let mut raw = 0u8;
        raw = pack_diffusion(raw, 2);
        assert_eq!(raw & 3, 2);
        assert_eq!((raw >> 2) & 7, 0);

        raw = pack_quartz_date(raw, 4);
        assert_eq!(raw, (4 << 2) | 2);
        assert_eq!(raw & 3, 2);
        assert_eq!((raw >> 2) & 7, 4);

        // changing diffusion preserves quartz date; out-of-range diffusion clamps to 3
        raw = pack_diffusion(raw, 9);
        assert_eq!(raw, 0x13);

        // out-of-range quartz date resets to 0 while preserving diffusion
        raw = pack_quartz_date(raw, 5);
        assert_eq!(raw, 3);

        // corrupt initial byte sanitizes before packing
        assert_eq!(pack_diffusion(0xFE, 1), 1);
        assert_eq!(pack_quartz_date(0xFE, 3), 3 << 2);
    }

    #[test]
    fn unbooted_exports_return_safe_defaults() {
        CAM.with(|slot| *slot.borrow_mut() = None);

        assert_eq!(cam_model(), 0);
        assert_eq!(cam_nv_base(), 0);
        assert_eq!(cam_press(0x01), 0);
        assert_eq!(cam_press(0x99), 0);
        assert_eq!(cam_tick(), 0);
        assert_eq!(cam_advance_ms(100), 0);
        assert!(cam_render().is_null());
        assert_eq!(cam_screen_id(), 0);
        assert_eq!(cam_color_mode(), 0);
        assert_eq!(cam_expo_mode(), 0);
        assert_eq!(cam_grid_mode(), 0);
        assert_eq!(cam_color_paper(), 0);
        assert_eq!(cam_engine(), 0);
        assert_eq!(cam_fill(), 0);
        assert_eq!(cam_min_shutter(), 0);
        assert_eq!(cam_peak_col(), 0);
        assert_eq!(cam_grain(), 0);
        assert_eq!(cam_halation(), 0);
        assert_eq!(cam_bw_paper(), 0);
        assert_eq!(cam_lut_slot(), 0);
        assert_eq!(cam_peak_sens(), 0);
        assert_eq!(cam_zebra_lvl(), 0);
        assert_eq!(cam_saved_crop(), 0);
        assert_eq!(cam_cm_effect(), 0);
        assert_eq!(cam_duotone_pal(), 0);
        assert_eq!(cam_diffusion(), 0);
        assert_eq!(cam_quartz_date(), 0);
        assert_eq!(cam_in_playback(), 0);
        assert_eq!(cam_capture_count(), 0);
        assert_eq!(cam_last_packed_cm(), 0);
        assert_eq!(cam_last_p1d(), 0);
        assert_eq!(cam_last_capture_dims(), 0);
        assert_eq!(cam_last_capture_iso(), 0);
        assert_eq!(cam_last_capture_m5_insns(), 0);
        assert_eq!(cam_r8(0xA000_0000), 0);
        assert_eq!(cam_r32(0xA000_0000), 0);

        // mutating exports are no-ops before boot
        cam_tilt(10, 64);
        cam_set_rtc_date(2026, 12, 2);
        cam_flush_nvram();
        cam_clear_sd_files();
        cam_set_cm(9);
        cam_set_grid(7);
        cam_set_color_paper(1);
        cam_set_engine(1);
        cam_set_fill(2);
        cam_set_min_shutter(3);
        cam_set_peak_col(1);
        cam_set_grain(2);
        cam_set_halation(3);
        cam_set_bw_paper(4);
        cam_set_lut_slot(1);
        cam_set_peak_sens(2);
        cam_set_zebra_lvl(3);
        cam_set_saved_crop(1);
        cam_set_cm_effect(5);
        cam_set_duotone_pal(2);
        cam_set_diffusion(2);
        cam_set_quartz_date(1);
        cam_w8(0xA000_0000, 1);

        // invalid boot & buffer pointers return 0 safely
        let junk = [0u8; 64];
        let mut out = [0u8; 16];
        unsafe {
            assert_eq!(cam_boot_pkg(core::ptr::null(), 0), 0);
            assert_eq!(cam_boot_pkg(junk.as_ptr(), junk.len()), 0);
            assert_eq!(cam_boot_split(core::ptr::null(), 0, junk.as_ptr(), junk.len()), 0);
            assert_eq!(cam_boot_split(junk.as_ptr(), junk.len(), junk.as_ptr(), junk.len()), 0);
            assert_eq!(cam_set_sd_lut(1, core::ptr::null(), 0), 0);
            assert_eq!(cam_mount_sd_file(core::ptr::null(), 0, junk.as_ptr(), junk.len()), 0);
            assert_eq!(cam_copy_last_capture_rgba(core::ptr::null_mut(), 16), 0);
            assert_eq!(cam_copy_last_capture_rgba(out.as_mut_ptr(), out.len()), 0);
            cam_set_scene(core::ptr::null(), 10, 10);
            cam_set_scene(junk.as_ptr(), usize::MAX, usize::MAX);
        }
    }
}
