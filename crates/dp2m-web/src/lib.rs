//! zero-dependency `wasm32-unknown-unknown` C-ABI bindings for `dp2m-emu::sim`

use std::cell::RefCell;
use std::slice;

use dp2m_emu::image::CameraModel;
use dp2m_emu::sim::{Camera, Key};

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

#[unsafe(no_mangle)]
pub extern "C" fn wasm_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return core::ptr::null_mut();
    }
    let mut buf = core::mem::ManuallyDrop::new(Vec::<u8>::with_capacity(len));
    buf.as_mut_ptr()
}

/// # Safety
/// `ptr` and `cap` must match a prior `wasm_alloc(cap)` call
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wasm_free(ptr: *mut u8, cap: usize) {
    if !ptr.is_null() && cap > 0 {
        // SAFETY: caller guarantees `ptr` and `cap` came from a prior `wasm_alloc(cap)`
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
    // SAFETY: caller guarantees `c78_ptr..+c78_len` is valid in linear memory
    let c78 = unsafe { slice::from_raw_parts(c78_ptr, c78_len) };
    // SAFETY: caller guarantees `firm_ptr..+firm_len` is valid in linear memory
    let firm = unsafe { slice::from_raw_parts(firm_ptr, firm_len) };
    if Camera::validate_split(c78, firm).is_err() {
        return 0;
    }
    // drop prior camera only after validating new images, before allocating 128 MiB SDRAM
    CAM.with(|slot| *slot.borrow_mut() = None);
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
    // SAFETY: caller guarantees `pkg_ptr..+pkg_len` is valid in linear memory
    let pkg = unsafe { slice::from_raw_parts(pkg_ptr, pkg_len) };
    if Camera::validate_package(pkg).is_err() {
        return 0;
    }
    CAM.with(|slot| *slot.borrow_mut() = None);
    match Camera::from_package(pkg) {
        Ok(cam) => {
            CAM.with(|slot| *slot.borrow_mut() = Some(cam));
            1
        }
        Err(_) => 0,
    }
}

/// 0 = unbooted, 1 = DP1M, 2 = DP2M, 3 = DP3M
#[unsafe(no_mangle)]
pub extern "C" fn cam_model() -> u32 {
    CAM.with(|slot| slot.borrow().as_ref().map_or(0, |c| model_code(c.model())))
}

/// active NVRAM base virtual address, or 0 if unbooted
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
    // SAFETY: caller guarantees `rgba_ptr..+len` is valid in linear memory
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
    // SAFETY: caller guarantees `ptr..+len` is valid in linear memory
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
    // SAFETY: caller guarantees `name_ptr..+name_len` is valid in linear memory
    let Ok(name) = core::str::from_utf8(unsafe { slice::from_raw_parts(name_ptr, name_len) }) else {
        return 0;
    };
    // SAFETY: caller guarantees `data_ptr..+data_len` is valid in linear memory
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

/// copies last capture RGBA8888 into `dst..+cap` and returns bytes copied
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
                    // SAFETY: caller guarantees `dst..+cap` is valid writable linear memory and `n <= cap`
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
        // SAFETY: `ptr` was allocated with capacity 128 by `wasm_alloc`
        unsafe { slice::from_raw_parts_mut(ptr, 128) }.fill(0x5A);
        // SAFETY: matches `wasm_alloc(128)` above
        unsafe { wasm_free(ptr, 128); }
        // SAFETY: null pointer is a documented no-op in `wasm_free`
        unsafe { wasm_free(core::ptr::null_mut(), 128); }
        // SAFETY: zero capacity is a documented no-op in `wasm_free`
        unsafe { wasm_free(ptr, 0); }
    }

    #[test]
    fn model_codes_cover_merrill_lineup() {
        assert_eq!(model_code(CameraModel::Dp1m), 1);
        assert_eq!(model_code(CameraModel::Dp2m), 2);
        assert_eq!(model_code(CameraModel::Dp3m), 3);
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
        assert_eq!(cam_in_playback(), 0);
        assert_eq!(cam_capture_count(), 0);
        assert_eq!(cam_last_packed_cm(), 0);
        assert_eq!(cam_last_p1d(), 0);
        assert_eq!(cam_r8(0xA000_0000), 0);
        assert_eq!(cam_r32(0xA000_0000), 0);

        cam_tilt(10, 64);
        cam_set_rtc_date(2026, 12, 2);
        cam_flush_nvram();
        cam_clear_sd_files();
        cam_set_cm(9);
        cam_set_grid(7);
        cam_w8(0xA000_0000, 1);

        let junk = [0u8; 64];
        let mut out = [0u8; 16];
        // SAFETY: null pointer is checked and rejected before dereference
        assert_eq!(unsafe { cam_boot_pkg(core::ptr::null(), 0) }, 0);
        // SAFETY: `junk` is a valid 64-byte slice
        assert_eq!(unsafe { cam_boot_pkg(junk.as_ptr(), junk.len()) }, 0);
        // SAFETY: null first pointer is checked before dereference; `junk` is valid
        assert_eq!(unsafe { cam_boot_split(core::ptr::null(), 0, junk.as_ptr(), junk.len()) }, 0);
        // SAFETY: `junk` is a valid 64-byte slice
        assert_eq!(unsafe { cam_boot_split(junk.as_ptr(), junk.len(), junk.as_ptr(), junk.len()) }, 0);
        // SAFETY: null pointer is checked before dereference
        assert_eq!(unsafe { cam_set_sd_lut(1, core::ptr::null(), 0) }, 0);
        // SAFETY: null name pointer is checked before dereference; `junk` is valid
        assert_eq!(unsafe { cam_mount_sd_file(core::ptr::null(), 0, junk.as_ptr(), junk.len()) }, 0);
        // SAFETY: null output pointer is checked before dereference
        assert_eq!(unsafe { cam_copy_last_capture_rgba(core::ptr::null_mut(), 16) }, 0);
        // SAFETY: `out` is a valid writable 16-byte buffer
        assert_eq!(unsafe { cam_copy_last_capture_rgba(out.as_mut_ptr(), out.len()) }, 0);
        // SAFETY: null pointer is checked before dereference
        unsafe { cam_set_scene(core::ptr::null(), 10, 10); }
        // SAFETY: `w * h * 4` overflows checked_mul and returns early before dereference
        unsafe { cam_set_scene(junk.as_ptr(), usize::MAX, usize::MAX); }
    }
}
