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
    let mut buf = core::mem::ManuallyDrop::new(Vec::<u8>::with_capacity(len));
    buf.as_mut_ptr()
}

/// # Safety
/// `ptr` & `cap` must match a prior `wasm_alloc(cap)` call
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wasm_free(ptr: *mut u8, cap: usize) {
    if !ptr.is_null() && cap > 0 {
        // SAFETY: caller guarantees ptr & cap came from a prior wasm_alloc(cap)
        drop(unsafe { Vec::from_raw_parts(ptr, 0, cap) });
    }
}

/// # Safety
/// `c78_ptr..+c78_len` & `firm_ptr..+firm_len` must be valid byte slices in linear memory
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cam_boot_split(
    c78_ptr: *const u8,
    c78_len: usize,
    firm_ptr: *const u8,
    firm_len: usize,
) -> u32 {
    // SAFETY: caller guarantees c78_ptr..+c78_len is valid in linear memory
    let c78 = unsafe { slice::from_raw_parts(c78_ptr, c78_len) };
    // SAFETY: caller guarantees firm_ptr..+firm_len is valid in linear memory
    let firm = unsafe { slice::from_raw_parts(firm_ptr, firm_len) };
    if Camera::validate_split(c78, firm).is_err() {
        return 0;
    }
    // drop prior camera before allocating SDRAM so wasm32 stays within memory budget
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
    // SAFETY: caller guarantees pkg_ptr..+pkg_len is valid in linear memory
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

#[unsafe(no_mangle)]
pub extern "C" fn cam_press(code: u8) -> u32 {
    let Some(key) = Key::from_code(code) else { return 0 };
    CAM.with(|slot| slot.borrow_mut().as_mut().map_or(0, |c| c.press(key) as u32))
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_tick() -> u32 {
    CAM.with(|slot| slot.borrow_mut().as_mut().is_some_and(Camera::tick) as u32)
}

#[unsafe(no_mangle)]
pub extern "C" fn cam_advance_ms(ms: u32) -> u32 {
    CAM.with(|slot| slot.borrow_mut().as_mut().map_or(0, |c| c.advance_ms(u64::from(ms)) as u32))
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
    CAM.with(|slot| {
        if let Some(c) = slot.borrow_mut().as_mut() {
            c.set_rtc_date(year, month, day);
        }
    });
}

/// # Safety
/// `rgba_ptr..+(w * h * 4)` must be a valid RGBA8888 buffer in linear memory
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cam_set_scene(rgba_ptr: *const u8, w: usize, h: usize) {
    // SAFETY: caller guarantees rgba_ptr..+(w * h * 4) is valid in linear memory
    let rgba = unsafe { slice::from_raw_parts(rgba_ptr, w * h * 4) };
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
    // SAFETY: caller guarantees ptr..+len is valid in linear memory
    let data = unsafe { slice::from_raw_parts(ptr, len) }.to_vec();
    CAM.with(|slot| slot.borrow_mut().as_mut().is_some_and(|c| c.set_sd_lut(lut_slot, data)) as u32)
}

/// # Safety
/// `name_ptr..+name_len` & `data_ptr..+data_len` must be valid byte slices in linear memory
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cam_mount_sd_file(
    name_ptr: *const u8,
    name_len: usize,
    data_ptr: *const u8,
    data_len: usize,
) -> u32 {
    // SAFETY: caller guarantees both slices are valid in linear memory
    let Ok(name) = core::str::from_utf8(unsafe { slice::from_raw_parts(name_ptr, name_len) }) else {
        return 0;
    };
    // SAFETY: caller guarantees data_ptr..+data_len is valid in linear memory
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
