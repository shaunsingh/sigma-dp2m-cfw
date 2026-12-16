//! m6m verification dispatched by camera feature domain
//!
//! hle checks execute patched arm with selected stock calls stubbed
//! rom checks compare image bytes or execute unstubbed stock routines, not physical silicon

use std::collections::BTreeMap;

use crate::image::CameraModel;
use crate::stock;

use super::{Build, FilmEntry, Report};

const FILM_MODE0: u32 = 9;
const MENU_LENS_DIST: u32 = 0x13E;
const MENU_SHUTTER_TYPE: u32 = 0x13F;
const MENU_LENS_SHUTTER: u32 = 0x140;
const LV_CMCM: u32 = 1;
const LV_MONO_Q7: u32 = 2;
const LV_KNOTS: u32 = 4;
const LV_MCAS: u32 = 8;
const LV_TINT: u32 = 16;

#[derive(Clone, Copy)]
struct ShutterAddrs {
    mode_site: u32,
    mode_old_getter: u32,
    tv_tbl_stock: u32,
    tv_tbl_lit1: u32,
    tv_flt_stock: u32,
    tv_flt_lit: u32,
    tv_scan1: u32,
    tv_scan5: u32,
    tv_dial_cmp30: u32,
    ae_state: u32,
    clk_state: u32,
    img_state: u32,
    cap_av_idx: u32,
}

#[derive(Clone, Copy)]
struct CaptureAddrs {
    hw_hist_256: u32,
    hw_hist_lv1: u32,
    hw_hist_lv2: u32,
    ae_lock_addr: u32,
    ae_meter_site: u32,
}

#[derive(Clone, Copy)]
struct WbAddrs {
    presets: u32,
    boot_site: u32,
    meas_site: u32,
    custom_extra: u32,
    custom_refresh: u32,
    // stock CWB write: NOR id 0x10 read BL, link prep, M5 send, link done
    cwb_site: u32,
    cwb_pre: u32,
    cwb_send: u32,
    cwb_post: u32,
    // ui dispatch BL to the stack unwind (half-press -> LV)
    scr_site: u32,
}

#[derive(Clone, Copy)]
struct ModelAddrs {
    usb_fifo_tx: u32,
    pocket_lock_site: u32,
    shutter: ShutterAddrs,
    capture: CaptureAddrs,
    wb: WbAddrs,
}

// rom addresses absent from stock metadata and elf symbols
fn model_addrs(model: CameraModel) -> ModelAddrs {
    match model {
        CameraModel::Dp1m => ModelAddrs {
            usb_fifo_tx: 0xA006_A098,
            pocket_lock_site: 0xA016_5B74,
            shutter: ShutterAddrs {
                mode_site: 0xA003_BE52,
                mode_old_getter: 0xA016_85E4,
                tv_tbl_stock: 0xA017_7604,
                tv_tbl_lit1: 0xA000_D7D0,
                tv_flt_stock: 0xA027_B9D8,
                tv_flt_lit: 0xA003_F36C,
                tv_scan1: 0xA000_D68E,
                tv_scan5: 0xA000_DE36,
                tv_dial_cmp30: 0xA003_F00E,
                ae_state: 0xA080_0F60,
                clk_state: 0xA080_7938,
                img_state: 0xA080_75B8,
                cap_av_idx: 0xA07B_1B30,
            },
            capture: CaptureAddrs {
                hw_hist_256: 0xA08A_91F0,
                hw_hist_lv1: 0xA016_5DF8,
                hw_hist_lv2: 0xA016_5E82,
                ae_lock_addr: 0xA07A_DFF8,
                ae_meter_site: 0xA000_D70C,
            },
            wb: WbAddrs {
                presets: 0xA07F_56C0,
                boot_site: 0xA017_055E,
                meas_site: 0xA001_D536,
                custom_extra: 0xA07E_C718,
                custom_refresh: 0xA004_BBD7,
                cwb_site: 0xA001_D78C,
                cwb_pre: 0xA001_DB5C,
                cwb_send: 0xA001_E758,
                cwb_post: 0xA001_DB6C,
                scr_site: 0xA004_347C,
            },
        },
        CameraModel::Dp2m => ModelAddrs {
            usb_fifo_tx: 0xA006_9E84,
            pocket_lock_site: 0xA016_595C,
            shutter: ShutterAddrs {
                mode_site: 0xA003_BC3A,
                mode_old_getter: 0xA016_83CC,
                tv_tbl_stock: 0xA017_7420,
                tv_tbl_lit1: 0xA000_D7DC,
                tv_flt_stock: 0xA027_B378,
                tv_flt_lit: 0xA003_F158,
                tv_scan1: 0xA000_D6A2,
                tv_scan5: 0xA000_DE4A,
                tv_dial_cmp30: 0xA003_EDFA,
                ae_state: 0xA080_08F8,
                clk_state: 0xA080_72D0,
                img_state: 0xA080_6F50,
                cap_av_idx: 0xA07B_13E0,
            },
            capture: CaptureAddrs {
                hw_hist_256: 0xA08A_8B88,
                hw_hist_lv1: 0xA016_5BE0,
                hw_hist_lv2: 0xA016_5C6A,
                ae_lock_addr: 0xA07A_D8B0,
                ae_meter_site: 0xA000_D720,
            },
            wb: WbAddrs {
                presets: 0xA07F_4F70,
                boot_site: 0xA017_0340,
                meas_site: 0xA001_D366,
                custom_extra: 0xA07E_BFC8,
                custom_refresh: 0xA004_B9C3,
                cwb_site: 0xA001_D5BC,
                cwb_pre: 0xA001_D98C,
                cwb_send: 0xA001_E588,
                cwb_post: 0xA001_D99C,
                scr_site: 0xA004_3268,
            },
        },
        CameraModel::Dp3m => ModelAddrs {
            usb_fifo_tx: 0xA006_A3A0,
            pocket_lock_site: 0xA016_5E7C,
            shutter: ShutterAddrs {
                mode_site: 0xA003_C14C,
                mode_old_getter: 0xA016_88C0,
                tv_tbl_stock: 0xA017_79E0,
                tv_tbl_lit1: 0xA000_D7C4,
                tv_flt_stock: 0xA027_BDB8,
                tv_flt_lit: 0xA003_F668,
                tv_scan1: 0xA000_D68A,
                tv_scan5: 0xA000_DE32,
                tv_dial_cmp30: 0xA003_F30A,
                ae_state: 0xA080_3580,
                clk_state: 0xA080_9F58,
                img_state: 0xA080_9BD8,
                cap_av_idx: 0xA07B_1F10,
            },
            capture: CaptureAddrs {
                hw_hist_256: 0xA08A_B810,
                hw_hist_lv1: 0xA016_6100,
                hw_hist_lv2: 0xA016_618A,
                ae_lock_addr: 0xA07A_E3D8,
                ae_meter_site: 0xA000_D708,
            },
            wb: WbAddrs {
                presets: 0xA07F_5AA0,
                boot_site: 0xA017_08AE,
                meas_site: 0xA001_D81A,
                custom_extra: 0xA07E_CAF8,
                custom_refresh: 0xA004_BED3,
                cwb_site: 0xA001_DA70,
                cwb_pre: 0xA001_DE40,
                cwb_send: 0xA001_EA3C,
                cwb_post: 0xA001_DE50,
                scr_site: 0xA004_3778,
            },
        },
    }
}

fn paper_nv(cls: u32) -> &'static str {
    match cls {
        1 => "color_paper",
        2 => "bw_paper",
        3 => "lut_slot",
        4 => "duotone_pal",
        _ => "",
    }
}

fn qs_slot_of(s: &stock::StockMap, getter_va: u32) -> Option<(u32, u32)> {
    for k in 0..8u32 {
        if getter_va == s.qs_slot_gs_base + 6 * k {
            return Some((k / 4, k % 4));
        }
    }
    None
}

fn menu_map(b: &Build) -> BTreeMap<u32, u32> {
    let mut out = BTreeMap::new();
    for name in b.catalog.menus.keys() {
        if let Some(hex) = name.strip_prefix("m_")
            && !hex.is_empty()
            && hex.bytes().all(|c| c.is_ascii_hexdigit())
            && let Ok(id) = u32::from_str_radix(hex, 16)
        {
            out.insert(id, b.sym(name));
        }
    }
    out
}

fn packed_of(f: &FilmEntry, nv: &BTreeMap<&str, u32>) -> u32 {
    if f.paper_cls == 0 {
        return f.packed;
    }
    let p = nv.get(paper_nv(f.paper_cls)).copied().unwrap_or(0);
    if (p == 9 || p == 10) && f.paper_cls == 1 {
        return 199 + ((f.packed - 23) >> 3);
    }
    if (p == 9 || p == 10) && f.paper_cls == 2 {
        return 215 + ((f.packed - 151) >> 3);
    }
    f.packed
        + if (1..=8).contains(&p) {
            p - 1
        } else {
            f.auto_paper
        }
}

fn expand_knots(k: &[u8; 18]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1024);
    let mut i = 0;
    for (sh, cnt) in [(4u32, 8usize), (6, 4), (7, 5)] {
        for _ in 0..cnt {
            let y0 = k[i] as i32;
            let dy = k[i + 1] as i32 - y0;
            for s in 0..(1i32 << sh) {
                let v = y0 + ((dy * s + (1 << (sh - 1))) >> sh);
                out.push((v & 0xFF) as u8);
            }
            i += 1;
        }
    }
    out
}

fn lv_matrix(cmcm: &[i32; 9], flags: u32, cc: &[i32; 9]) -> [u16; 14] {
    let mut m = [0u16; 14];
    m[9] = 0x004D;
    m[10] = 0x0096;
    m[11] = 0x001D;
    m[12] = 0x0200;
    for i in 0..3 {
        for j in 0..3 {
            let v = if flags & LV_MONO_Q7 != 0 {
                cmcm[i * 3 + j]
            } else {
                let s = (cmcm[i * 3] * cc[j]
                    + cmcm[i * 3 + 1] * cc[3 + j]
                    + cmcm[i * 3 + 2] * cc[6 + j]
                    + 512)
                    >> 10;
                s.clamp(-2047, 2047)
            };
            m[i * 3 + j] = (v as u16) & 0x0FFF;
        }
    }
    m
}

fn lv_rmatrix(cc: &[i32; 9], cmcm: &[i32; 9]) -> [u16; 14] {
    let mut m = [0u16; 14];
    m[9] = 0x004D;
    m[10] = 0x0096;
    m[11] = 0x001D;
    m[12] = 0x0200;
    for i in 0..3 {
        for j in 0..3 {
            let s = (cc[i * 3] * cmcm[j]
                + cc[i * 3 + 1] * cmcm[3 + j]
                + cc[i * 3 + 2] * cmcm[6 + j]
                + 512)
                >> 10;
            m[i * 3 + j] = (s.clamp(-2047, 2047) as u16) & 0x0FFF;
        }
    }
    m
}

mod capture;
mod core;
mod exif;
mod focus;
mod hooks;
mod hud;
mod iq;
mod lut;
mod lv;
mod menus;
mod shutter;
mod usb;
mod wb;

pub fn run(b: &Build, r: &mut Report) -> Result<(), String> {
    core::check_invariants(b, r);
    core::check_rt(b, r)?;
    hooks::check_hooks(b, r)?;
    menus::check_menus(b, r)?;
    menus::check_strings(b, r)?;
    let addrs = menus::check_settings(b, r)?;
    menus::check_bracketing(b, r)?;
    menus::check_min_shutter(b, r, addrs["minshutter"])?;
    menus::check_auto_iso50(b, r)?;
    menus::check_iso_auto_menu(b, r)?;
    exif::check_ipc(b, r, &addrs)?;
    exif::check_makernote(b, r)?;
    exif::check_exif_dims(b, r)?;
    exif::check_exif_metadata(b, r, &addrs)?;
    exif::check_qv_and_pb_crop(b, r, addrs["saved_crop"])?;
    lv::check_lv(b, r)?;
    lv::check_ycap(b, r)?;
    hud::check_hud(b, r, addrs["peakcol"], addrs["peaksens"], addrs["zebralvl"])?;
    hud::check_exp_comp(b, r)?;
    focus::check_af_limit(b, r)?;
    focus::check_focusing(b, r)?;
    shutter::check_shutter_mode_and_screen25(b, r, &addrs)?;
    shutter::check_fast_electronic_shutter(b, r, &addrs)?;
    capture::check_advanced_capture(b, r)?;
    iq::check_dynamic_range_and_long_exp(b, r)?;
    iq::check_long_exp_and_btop(b, r)?;
    capture::check_ael_screenshot(b, r)?;
    menus::check_qs_autohide(b, r)?;
    menus::check_pic_settings_color_effect(b, r)?;
    menus::check_pocket_lock_and_cm_filter(b, r)?;
    menus::check_lcd_and_dial(b, r)?;
    wb::check_custom_wb(b, r)?;
    lut::check_lut_push(b, r, addrs["lut_slot"])?;
    Ok(())
}
