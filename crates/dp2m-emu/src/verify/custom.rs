//! custom suite (133 checks): F1/F2 custom exposure modes, NOR persistence, setter transitions,
//! slot save/compare/reload, LV widget 0x2E, menu 0x05, MODE screen 23, Custom Mode Setting screen 31.

use std::cell::RefCell;
use std::rc::Rc;

use crate::machine::{Machine, Nor, STACK, outside};
use crate::stock;

use super::{Build, Report};

const SZ: usize = 0x8C;
const CS_MAGIC: u32 = 0x4334_4335;
const FX_MAGIC_V4: u32 = 0x4658_3034;
const FX_MAGIC_V5: u32 = 0x4658_3035;
const FX_MAGIC_V6: u32 = 0x4658_3036;
const FX_MAGIC: u32 = 0x4658_3037;
const QS_MAGIC: u32 = 0x5153_3034;
const IQ_MAGIC: u32 = 0x4951_3031;
const GL_MAGIC: u32 = 0x474C_3031;
const AEL_MAGIC: u32 = 0x4145_3031;
const CM_MAGIC: u32 = 0x434D_3031;
const FV_MAGIC: u32 = 0x4656_3031;
const OV_MAGIC: u32 = 0x4F56_3031;
const AEL_TAP_DEF: u16 = 0x013F; // MENU_SHUTTER_TYPE
const AEL_HOLD_DEF: u16 = 0x0001; // ISO Sensitivity
const FX_RAW_N: usize = 13;
const FX_N: usize = 16;
const NV_MAGIC: u32 = 0x2012_0918;
const FAKE_ICON: u32 = 0xA1F0_0000;
type CallLog = Rc<RefCell<Vec<(&'static str, [u32; 4])>>>;

fn slot_of(mode: u32) -> Option<usize> {
    match mode {
        5 => Some(0),
        6 => Some(1),
        7 => Some(2),
        9 => Some(3),
        10 => Some(4),
        _ => None,
    }
}

fn pat(tag: u8, prog: u8) -> Vec<u8> {
    let mut v = Vec::with_capacity(SZ);
    v.push(prog);
    for i in 1..SZ {
        v.push(tag.wrapping_add(i as u8));
    }
    v
}

pub fn run(b: &Build, r: &mut Report) -> Result<bool, String> {
    if !b.has_all(&["cs", "expo_switch", "slot_ptr", "mode_strip", "custom_icons"]) {
        return Ok(false);
    }
    let s = b.img.stock();
    let fx_nv = [
        s.nv_color_paper,
        s.nv_engine,
        s.nv_fill,
        s.nv_minshutter,
        s.nv_grain,
        s.nv_halation,
        s.nv_bw_paper,
        s.nv_lut_slot,
        s.nv_saved_crop,
        s.nv_block + 0x10,
        s.nv_block + 0x11,
        s.nv_bw_auto_iso_max,
        s.nv_block + 0x13,
    ];
    let cs_sym = b.sym_info("cs");
    let (cs, cs_end) = (cs_sym.va(), cs_sym.va() + cs_sym.size);
    let si4 = b.cat("SID_F1") - stock::STOCK_SIDS;
    let si5 = b.cat("SID_F2") - stock::STOCK_SIDS;
    let (mode_icon, widget_icon) = (b.cat("ICON_LABEL_MODE"), b.cat("ICON_LABEL_WIDGET"));
    let rom_cur = b.img.rd(s.nv_defaults + 0x3C, SZ).to_vec();

    // Static checks
    for &(site, sym) in &s.custom_hooks {
        r.eq(b.img.bl_target(site), Some(b.sym(sym)), format!("BL @ {site:#x} -> {sym}"));
    }
    r.eq(b.img.u32(s.mode_pool_word), b.sym("mode_strip") + 4, "MODE pool word -> mode_strip.cell");
    r.eq(b.img.u32(s.custom_icons_pool_word), b.sym("custom_icons"), "Custom Mode Setting pool word -> custom_icons");
    let imms: &[(u32, u16)] = &s.custom_halfs;
    let got_imms: Vec<(u32, u16)> = imms.iter().map(|&(a, _)| (a, b.img.u16(a))).collect();
    r.eq(got_imms, imms.to_vec(), format!("{} immediates", imms.len()));

    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    let calls: CallLog = Rc::new(RefCell::new(Vec::new()));
    let rects: Rc<RefCell<Vec<[u16; 4]>>> = Rc::new(RefCell::new(Vec::new()));

    let extra_stubs = [
        ("clear", s.fill_box, None),
        ("blit", s.blit, None),
        ("str", s.ui_string, Some(0)),
    ];
    for &(name, va, ret) in s.custom_stubs.iter().chain(extra_stubs.iter()) {
        let cc = Rc::clone(&calls);
        m.stub_on(va, move |c| {
            cc.borrow_mut().push((name, [c.r[0], c.r[1], c.r[2], c.r[3]]));
            ret
        });
    }
    for (name, va) in [("hilite", s.custom_hilite_fn), ("box", s.custom_box_fn)] {
        let (cc, rc) = (Rc::clone(&calls), Rc::clone(&rects));
        m.stub_on(va, move |c| {
            cc.borrow_mut().push((name, [c.r[0], c.r[1], c.r[2], c.r[3]]));
            let p = c.r[0];
            rc.borrow_mut().push(core::array::from_fn(|k| c.r16_be(p + (2 * k) as u32)));
            None
        });
    }
    {
        let cc = Rc::clone(&calls);
        m.stub_on(s.icon_get, move |c| {
            let i = c.r[0];
            cc.borrow_mut().push(("icon", [i, c.r[1], c.r[2], c.r[3]]));
            let (w, h): (u16, u16) = if (0xAF..0xB7).contains(&i) || (i >> 10) == (mode_icon >> 10) {
                (51, 31)
            } else if (0xB7..0xBA).contains(&i) || (i >> 10) == (widget_icon >> 10) {
                (35, 20)
            } else if i == 0x96 || i == 0x97 {
                (13, 16)
            } else {
                (11, 11)
            };
            c.w32(FAKE_ICON, FAKE_ICON + 0x100);
            c.w16(FAKE_ICON + 4, w);
            c.w16(FAKE_ICON + 6, h);
            Some(FAKE_ICON)
        });
    }
    let nor = Nor::install(&mut m);

    let nv = (s.nv_block, s.nv_block + stock::NV_LEN as u32);
    let csr = (cs, cs_end);
    let ettr_r = b.syms.get("ettr").map_or((0, 0), |e| (e.va(), e.va() + e.size.max(12)));
    let dfs_r = b.syms.get("cached_dfs").map_or((0, 0), |e| (e.va(), e.va() + 4));
    let sh = (s.expo_prev, s.expo_shadow + 1);
    let buf = (Nor::BUF, Nor::BUF + 0x800);

    let cs_sz = cs_sym.size as usize;
    let nor_end = 0x400 + cs_sz;
    let nor_wlen = 0x3F8 + cs_sz;

    let qs_ext_def: [u16; 8] = [
        0x325,
        0x320,
        (0x200 | s.menu_grid) as u16,
        0x32B,
        0x32A,
        0x322,
        0x321,
        0x326,
    ];
    let qs_ext_custom: [u16; 8] = [
        0x0009,
        0x0006,
        0x0001,
        0x032B,
        0x000A,
        0x000B,
        0x000C,
        0x0320,
    ];
    let qs_off = 4 + 2 * SZ + 4 + 6 * FX_N; // +0x180 (naturally 4-byte aligned, no fx_pad)
    let iq_cur_off = qs_off + 20 + 4; // +0x198 (cs.iq_cur[0..2] inside GL01)
    let nv_peakcol = s.nv_block + 0x08;
    let nv_peaksens = s.nv_block + 0x0D;
    let nv_zebralvl = s.nv_block + 0x0E;

    let mut cs_rom = CS_MAGIC.to_be_bytes().to_vec();
    cs_rom.extend_from_slice(&rom_cur);
    cs_rom.extend_from_slice(&rom_cur);
    cs_rom.extend_from_slice(&FX_MAGIC.to_be_bytes());
    cs_rom.resize(qs_off, 0);
    cs_rom.extend_from_slice(&QS_MAGIC.to_be_bytes());
    for v in qs_ext_def {
        cs_rom.extend_from_slice(&v.to_be_bytes());
    }
    cs_rom.extend_from_slice(&GL_MAGIC.to_be_bytes());
    cs_rom.extend_from_slice(&0u32.to_be_bytes());
    cs_rom.extend_from_slice(&AEL_MAGIC.to_be_bytes());
    cs_rom.extend_from_slice(&AEL_TAP_DEF.to_be_bytes());
    cs_rom.extend_from_slice(&AEL_HOLD_DEF.to_be_bytes());
    cs_rom.extend_from_slice(&CM_MAGIC.to_be_bytes());
    cs_rom.extend_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
    cs_rom.extend_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
    cs_rom.extend_from_slice(&FV_MAGIC.to_be_bytes());
    cs_rom.extend_from_slice(&[0u8; 32]);
    cs_rom.extend_from_slice(&OV_MAGIC.to_be_bytes());
    cs_rom.resize(cs_sz, 0);

    let mut cs_test = CS_MAGIC.to_be_bytes().to_vec();
    cs_test.extend_from_slice(&pat(0x50, 3));
    cs_test.extend_from_slice(&pat(0x60, 4));
    cs_test.extend_from_slice(&FX_MAGIC.to_be_bytes());
    // byte 13 packs the 5 custom Focusing settings; bytes 14..15 pack per-slot shooting IQ/DR/Horizon/HL/LongExp
    let fx_slots: [[u8; FX_N]; 5] = [
        [1, 1, 2, 3, 1, 0, 2, 0, 1, 3, 1, 1, 0x05, 0x15, 0x45, 0x09],
        [2, 0, 0, 1, 0, 1, 3, 1, 0, 7, 2, 0, 0x0A, 0xA6, 0x8A, 0x13],
        [3, 1, 1, 4, 1, 1, 0, 2, 1, 5, 4, 1, 0x0F, 0x3B, 0x1E, 0x04],
        [4, 1, 3, 2, 1, 0, 5, 3, 1, 10, 7, 1, 0x13, 0xC4, 0x52, 0x22],
        [5, 0, 1, 5, 0, 1, 6, 4, 0, 2, 8, 0, 0x02, 0x9F, 0x27, 0x18],
    ];
    let fx_bak_init: [u8; FX_N] = [7, 1, 2, 6, 1, 1, 7, 5, 1, 8, 3, 1, 0x09, 0x29, 0x49, 0x0E];
    for s in &fx_slots {
        cs_test.extend_from_slice(s);
    }
    cs_test.extend_from_slice(&fx_bak_init);
    cs_test.extend_from_slice(&QS_MAGIC.to_be_bytes());
    for v in qs_ext_custom {
        cs_test.extend_from_slice(&v.to_be_bytes());
    }
    cs_test.extend_from_slice(&GL_MAGIC.to_be_bytes());
    cs_test.extend_from_slice(&[0x49u8, 0x0Eu8]);
    cs_test.extend_from_slice(&0x02A5u16.to_be_bytes());
    cs_test.extend_from_slice(&AEL_MAGIC.to_be_bytes());
    cs_test.extend_from_slice(&(stock::MENU_SAVED_CROP as u16).to_be_bytes());
    cs_test.extend_from_slice(&(stock::MENU_GRAIN as u16).to_be_bytes());
    cs_test.extend_from_slice(&CM_MAGIC.to_be_bytes());
    cs_test.extend_from_slice(&0xFFFF_FFFBu32.to_be_bytes());
    cs_test.extend_from_slice(&0xFFFF_FEFFu32.to_be_bytes());
    cs_test.extend_from_slice(&FV_MAGIC.to_be_bytes());
    let mut fav = [0u8; 32];
    fav[..3].copy_from_slice(&[9, 3, 4]);
    cs_test.extend_from_slice(&fav);
    cs_test.extend_from_slice(&OV_MAGIC.to_be_bytes());
    cs_test.extend_from_slice(&0x0019u16.to_be_bytes()); // aspect=1 (21:9), level=1, peak=1
    cs_test.resize(cs_sz, 0);

    let fx_rd = |m: &Machine| -> [u8; FX_N] {
        let mut out = [0u8; FX_N];
        for k in 0..FX_RAW_N {
            out[k] = m.u8(fx_nv[k]);
        }
        let lo = (m.u8(nv_peakcol) >> 2) & 0x0F;
        let hi = (m.u8(nv_peaksens) >> 2) & 0x0F;
        out[FX_RAW_N] = lo | (hi << 4);
        out[FX_RAW_N + 1] = m.u8(cs + iq_cur_off as u32);
        out[FX_RAW_N + 2] = m.u8(cs + iq_cur_off as u32 + 1);
        out
    };
    let fx_wr = |m: &mut Machine, v: &[u8; FX_N]| {
        for k in 0..FX_RAW_N {
            m.w8(fx_nv[k], v[k]);
        }
        let f = v[FX_RAW_N];
        let pc = m.u8(nv_peakcol);
        let ps = m.u8(nv_peaksens);
        m.w8(nv_peakcol, (pc & !0x3C) | ((f & 0x0F) << 2));
        m.w8(nv_peaksens, (ps & !0x3C) | (((f >> 4) & 0x0F) << 2));
        m.w8(cs + iq_cur_off as u32, v[FX_RAW_N + 1]);
        m.w8(cs + iq_cur_off as u32 + 1, v[FX_RAW_N + 2]);
    };
    let fx_slot_rd = |m: &Machine, i: usize| -> [u8; FX_N] {
        let off = cs + 4 + (2 * SZ + 4 + i * FX_N) as u32;
        core::array::from_fn(|k| m.u8(off + k as u32))
    };

    let slot_rd = |m: &Machine, i: usize| -> Vec<u8> {
        if i < 3 {
            m.rd(s.nv_slots + (i * SZ) as u32, SZ)
        } else {
            m.rd(cs + 4 + ((i - 3) * SZ) as u32, SZ)
        }
    };
    let seq = || -> Vec<&'static str> {
        calls
            .borrow()
            .iter()
            .map(|c| c.0)
            .filter(|&n| matches!(n, "apply" | "still" | "movie"))
            .collect()
    };

    m.cpu.start_write_log(&[STACK, (FAKE_ICON, FAKE_ICON + 8)]);
    let call = |m: &mut Machine, va: u32, args: &[u32]| -> Result<u32, String> {
        calls.borrow_mut().clear();
        rects.borrow_mut().clear();
        m.cpu.clear_write_log();
        m.call_ext(va, args, &[], 2_000_000)
    };

    // NOR load (boot) with and without record
    let mut nv_img = b.img.rd(s.nv_defaults, stock::NV_PERSIST).to_vec();
    nv_img[0x3C..0x3C + SZ].copy_from_slice(&pat(0x10, 2));
    nv_img[0x77] = 2; // keep stock grid valid (0..7) so nv_load_copy preserves exact bytes
    {
        let mut d = nor.data.borrow_mut();
        d[0..4].copy_from_slice(&NV_MAGIC.to_be_bytes());
        d[0x20..0x3E4].copy_from_slice(&nv_img);
        d[0x400..nor_end].copy_from_slice(&cs_test);
    }
    m.wr(cs, &vec![0xA5; cs_sz]);
    call(&mut m, s.nv_load, &[s.nv_block])?;
    r.check(m.rd(s.nv_block, stock::NV_PERSIST) == nv_img, "load: stock 0x3C4 B copied");
    r.check(m.rd(cs, cs_sz) == nor.data.borrow()[0x400..nor_end], "load: F1/F2 + film FX record restored from NOR 0x400");
    r.eq(outside(m.cpu.write_log(), &[nv, csr, s.hdr_words, buf]), vec![], "load: no stray writes");
    nor.data.borrow_mut()[0x400..0x404].fill(0xFF);
    call(&mut m, s.nv_load, &[s.nv_block])?;
    r.check(m.rd(cs, cs_sz) == cs_rom, "load: missing magic -> ROM defaults");
    // legacy grid 8..20 upgrade migration (no OV01 magic yet -> migrate into OV01 and reset NV+0x77 = 0)
    nor.data.borrow_mut()[0x20 + 0x77] = 15; // legacy Focus Peaking
    call(&mut m, s.nv_load, &[s.nv_block])?;
    r.check(
        m.u8(s.nv_block + 0x77) == 0 && m.call(b.sym("iq_peaking_on"), &[])? == 1,
        "load: legacy grid 15 migrates into OV01 peaking=1 and clears NV_GRID to 0",
    );
    nor.data.borrow_mut()[0x20 + 0x77] = 2;
    // legacy NOR record (valid C4C5 magic, missing FX01 magic): preserves F1/F2 and zero-inits FX
    nor.data.borrow_mut()[0x400..0x404].copy_from_slice(&CS_MAGIC.to_be_bytes());
    nor.data.borrow_mut()[0x51C..0x520].fill(0xFF);
    call(&mut m, s.nv_load, &[s.nv_block])?;
    r.check(
        m.rd(cs + 4, 2 * SZ) == cs_test[4..4 + 2 * SZ]
            && m.u32(cs + 0x11C) == FX_MAGIC
            && m.rd(cs + 0x120, 6 * FX_N).iter().all(|&b| b == 0),
        "load: legacy C4C5 without FX01 preserves F1/F2 and zeroes FX slots",
    );
    // legacy NOR record (valid C4C5 + FX04 + QS04 at old offset 0x168): migrates to FX06 + preserves 12 FX bytes & QS3/QS4
    {
        let mut cs_v4 = CS_MAGIC.to_be_bytes().to_vec();
        cs_v4.extend_from_slice(&pat(0x50, 3));
        cs_v4.extend_from_slice(&pat(0x60, 4));
        cs_v4.extend_from_slice(&FX_MAGIC_V4.to_be_bytes());
        for s in &fx_slots {
            cs_v4.extend_from_slice(&s[..12]);
        }
        cs_v4.extend_from_slice(&fx_bak_init[..12]);
        cs_v4.extend_from_slice(&QS_MAGIC.to_be_bytes());
        for v in qs_ext_custom {
            cs_v4.extend_from_slice(&v.to_be_bytes());
        }
        cs_v4.resize(cs_sz, 0);
        nor.data.borrow_mut()[0x400..nor_end].copy_from_slice(&cs_v4);
        call(&mut m, s.nv_load, &[s.nv_block])?;
        let mut mig_ok = m.rd(cs + 4, 2 * SZ) == cs_test[4..4 + 2 * SZ]
            && m.u32(cs + 0x11C) == FX_MAGIC
            && m.u32(cs + qs_off as u32) == QS_MAGIC
            && m.rd(cs + qs_off as u32 + 4, 16) == cs_test[qs_off + 4..qs_off + 20];
        for (i, slot) in fx_slots.iter().enumerate() {
            let got = fx_slot_rd(&m, i);
            if got[..12] != slot[..12] || got[12] != 0 || got[13] != 0 || got[14] != 0 || got[15] != 0 {
                mig_ok = false;
            }
        }
        let got_bak = fx_slot_rd(&m, 5);
        if got_bak[..12] != fx_bak_init[..12] || got_bak[12] != 0 || got_bak[13] != 0 || got_bak[14] != 0 || got_bak[15] != 0 {
            mig_ok = false;
        }
        r.check(mig_ok, "load: legacy C4C5+FX04+QS04 migrates cleanly to FX07 preserving 12 FX bytes + QS3/QS4 with NV_EXTRA_FX=0 & focus/iq=0");
    }
    // legacy NOR record (valid C4C5 + FX05 + QS04 at old offset 0x170): migrates to FX07 + preserves all 13 FX bytes & QS3/QS4
    {
        let mut cs_v5 = CS_MAGIC.to_be_bytes().to_vec();
        cs_v5.extend_from_slice(&pat(0x50, 3));
        cs_v5.extend_from_slice(&pat(0x60, 4));
        cs_v5.extend_from_slice(&FX_MAGIC_V5.to_be_bytes());
        for s in &fx_slots {
            cs_v5.extend_from_slice(&s[..13]);
        }
        cs_v5.extend_from_slice(&fx_bak_init[..13]);
        cs_v5.extend_from_slice(&[0u8; 2]); // old FX05 fx_pad
        cs_v5.extend_from_slice(&QS_MAGIC.to_be_bytes());
        for v in qs_ext_custom {
            cs_v5.extend_from_slice(&v.to_be_bytes());
        }
        cs_v5.resize(cs_sz, 0);
        nor.data.borrow_mut()[0x400..nor_end].copy_from_slice(&cs_v5);
        call(&mut m, s.nv_load, &[s.nv_block])?;
        let mut mig_ok = m.rd(cs + 4, 2 * SZ) == cs_test[4..4 + 2 * SZ]
            && m.u32(cs + 0x11C) == FX_MAGIC
            && m.u32(cs + qs_off as u32) == QS_MAGIC
            && m.rd(cs + qs_off as u32 + 4, 16) == cs_test[qs_off + 4..qs_off + 20];
        for (i, slot) in fx_slots.iter().enumerate() {
            let got = fx_slot_rd(&m, i);
            if got[..13] != slot[..13] || got[13] != 0 || got[14] != 0 || got[15] != 0 {
                mig_ok = false;
            }
        }
        let got_bak = fx_slot_rd(&m, 5);
        if got_bak[..13] != fx_bak_init[..13] || got_bak[13] != 0 || got_bak[14] != 0 || got_bak[15] != 0 {
            mig_ok = false;
        }
        r.check(mig_ok, "load: legacy C4C5+FX05+QS04 migrates cleanly to FX07 preserving 13 FX bytes + QS3/QS4 with focus/iq=0");
    }
    // legacy NOR record (valid C4C5 + FX06 + QS04 + IQ01): migrates to FX07 + GL01 preserving 14 FX bytes, QS3/QS4, and IQ/prefs
    {
        let mut cs_v6 = CS_MAGIC.to_be_bytes().to_vec();
        cs_v6.extend_from_slice(&pat(0x50, 3));
        cs_v6.extend_from_slice(&pat(0x60, 4));
        cs_v6.extend_from_slice(&FX_MAGIC_V6.to_be_bytes());
        for s in &fx_slots {
            cs_v6.extend_from_slice(&s[..14]);
        }
        cs_v6.extend_from_slice(&fx_bak_init[..14]);
        cs_v6.extend_from_slice(&QS_MAGIC.to_be_bytes());
        for v in qs_ext_custom {
            cs_v6.extend_from_slice(&v.to_be_bytes());
        }
        cs_v6.extend_from_slice(&IQ_MAGIC.to_be_bytes());
        cs_v6.extend_from_slice(&0x83A0_08E5u32.to_be_bytes()); // pocket_lock=1, lexp=3, dr400(bit23+7:6=3), hl=1, horizon=1, cnr=1,lnr=1,sh=2
        cs_v6.resize(cs_sz, 0);
        nor.data.borrow_mut()[0x400..nor_end].copy_from_slice(&cs_v6);
        call(&mut m, s.nv_load, &[s.nv_block])?;
        let mut mig_ok = m.rd(cs + 4, 2 * SZ) == cs_test[4..4 + 2 * SZ]
            && m.u32(cs + 0x11C) == FX_MAGIC
            && m.u32(cs + qs_off as u32) == QS_MAGIC
            && m.rd(cs + qs_off as u32 + 4, 16) == cs_test[qs_off + 4..qs_off + 20]
            && m.u32(cs + (qs_off + 20) as u32) == GL_MAGIC
            && m.u8(cs + iq_cur_off as u32) == 0xA5
            && m.u8(cs + iq_cur_off as u32 + 1) == 0x0F
            && m.u16(cs + (iq_cur_off + 2) as u32) == 0x0200;
        for (i, slot) in fx_slots.iter().enumerate() {
            let got = fx_slot_rd(&m, i);
            if got[..14] != slot[..14] || got[14] != 0xA5 || got[15] != 0x0F {
                mig_ok = false;
            }
        }
        r.check(mig_ok, "load: legacy C4C5+FX06+QS04+IQ01 migrates cleanly to FX07+GL01 preserving 14 FX bytes, QS3/QS4, and per-slot IQ");
    }
    // corrupt OOB mf_enlarge (bits[6:4] = 5..7) in FX07 focus byte sanitizes mf_enlarge -> 0 while keeping af_priority & low nibble
    {
        let mut cs_oob = cs_test.clone();
        cs_oob[0x120 + 13] = 0xF5; // mf_enlarge=7 (OOB), af_priority=1, lo=5 -> 0x85
        nor.data.borrow_mut()[0x400..nor_end].copy_from_slice(&cs_oob);
        call(&mut m, s.nv_load, &[s.nv_block])?;
        r.eq(fx_slot_rd(&m, 0)[13], 0x85, "load: OOB FX07 focus mf_enlarge sanitizes to 0 while preserving af_priority & low nibble");
    }
    // legacy NOR record (valid C4C5 + FX07, missing QS04 magic): preserves F1/F2 + FX and seeds QS3/QS4 defaults
    nor.data.borrow_mut()[0x400..nor_end].copy_from_slice(&cs_test);
    nor.data.borrow_mut()[0x400 + qs_off..0x400 + qs_off + 4].fill(0xFF);
    call(&mut m, s.nv_load, &[s.nv_block])?;
    r.check(
        m.rd(cs + 4, 2 * SZ) == cs_test[4..4 + 2 * SZ]
            && m.u32(cs + 0x11C) == FX_MAGIC
            && m.rd(cs + 0x120, 6 * FX_N) == cs_test[0x120..0x120 + 6 * FX_N]
            && m.u32(cs + qs_off as u32) == QS_MAGIC
            && m.rd(cs + qs_off as u32 + 4, 16) == cs_rom[qs_off + 4..qs_off + 20],
        "load: legacy C4C5+FX07 without QS04 preserves F1/F2+FX and seeds QS3/QS4 defaults",
    );
    // corrupt QS3 slot id with valid QS04 magic sanitizes only the corrupt slot to default
    nor.data.borrow_mut()[0x400..nor_end].copy_from_slice(&cs_test);
    nor.data.borrow_mut()[0x400 + qs_off + 4..0x400 + qs_off + 6].copy_from_slice(&0xDEADu16.to_be_bytes());
    call(&mut m, s.nv_load, &[s.nv_block])?;
    r.check(
        m.u16(cs + qs_off as u32 + 4) == qs_ext_def[0]
            && m.u16(cs + qs_off as u32 + 6) == qs_ext_custom[1],
        "load: corrupt QS3 slot id sanitizes to default while keeping valid custom slots",
    );
    nor.data.borrow_mut()[0x400..nor_end].copy_from_slice(&cs_test);
    call(&mut m, s.nv_load, &[s.nv_block])?;

    let mut s012 = pat(0x20, 1);
    s012.extend_from_slice(&pat(0x30, 2));
    s012.extend_from_slice(&pat(0x40, 3));
    m.wr(s.nv_slots, &s012);
    m.wr(s.nv_backup, &pat(0x70, 0));
    nor.writes.borrow_mut().clear();
    m.wr(Nor::BUF, &[0xEE; 0x800]);
    call(&mut m, s.nv_flush, &[])?;
    let nw: Vec<(u32, u32)> = nor.writes.borrow().iter().map(|&(o, n, _)| (o, n)).collect();
    r.eq(nw, vec![(8, nor_wlen as u32)], format!("flush: one NOR write (8, {nor_wlen:#x})"));
    let wbuf = nor.writes.borrow().first().map_or_else(|| vec![0u8; 0x800], |w| w.2.clone());
    r.check(wbuf[0x18..0x3DC] == m.rd(s.nv_block, stock::NV_PERSIST)[..], "flush: stock NVRAM block at NOR 0x20");
    r.check(wbuf[0x3DC..0x3F8].iter().all(|&x| x == 0), "flush: NOR 0x3E4..0x3FF zeroed");
    r.check(wbuf[0x3F8..nor_wlen] == cs_test[..], "flush: magic + slots 3/4 + film FX at NOR 0x400");
    r.eq(outside(m.cpu.write_log(), &[nv, buf]), vec![], "flush: no stray writes");
    nor.data.borrow_mut()[8..8 + nor_wlen].copy_from_slice(&wbuf);
    m.wr(cs, &vec![0u8; cs_sz]);
    call(&mut m, s.nv_load, &[s.nv_block])?;
    r.check(m.rd(cs, cs_sz) == cs_test, "flush -> load round trip (F1/F2 + film FX)");
    m.wr(cs, &vec![0xA5; cs_sz]);
    call(&mut m, s.nv_flush, &[])?;
    r.check(nor.writes.borrow().last().unwrap().2[0x3F8..nor_wlen] == cs_rom[..], "flush with uninitialized RAM -> ROM defaults");
    m.wr(cs, &cs_test);

    let saved = m.rd(s.nv_block, stock::NV_LEN);
    call(&mut m, s.nv_reset, &[])?;
    r.check(m.rd(s.nv_block, stock::NV_PERSIST) == b.img.rd(s.nv_defaults, stock::NV_PERSIST), "reset: NVRAM block = ROM");
    r.check(m.rd(cs, cs_sz) == cs_rom, "reset: F1/F2 + film FX = ROM defaults");
    r.eq(outside(m.cpu.write_log(), &[nv, csr]), vec![], "reset: no stray writes");
    m.wr(s.nv_block, &saved);
    m.wr(cs, &cs_test);

    // Program resolver
    let mut bad_res = Vec::new();
    for prog in 0..6u8 {
        m.w8(s.nv_cur, prog);
        for mode in 0..11u8 {
            m.w8(s.nv_expo, mode);
            let got = call(&mut m, s.expo_program_fn, &[])?;
            let exp = if mode <= 4 || mode == 8 {
                mode as u32
            } else {
                match prog { 1 => 0, 3 => 2, 4 => 1, _ => 3 }
            };
            if got != exp {
                bad_res.push((mode, prog, got, exp));
            }
        }
    }
    r.eq(bad_res, vec![], "resolver: modes 0..10 x program 0..5");

    // Setter transitions
    let p_set = pat(0x10, 2);
    let trans = |m: &mut Machine, r: &mut Report, label: &str, old: u8, new: u8, cur: &[u8], exp_cur: &[u8], exp_backup: Option<&[u8]>, exp_seq: &[&str]| -> Result<(), String> {
        m.w8(s.nv_expo, old);
        m.w8(s.expo_shadow, old);
        m.wr(s.nv_cur, cur);
        let b0 = m.rd(s.nv_backup, SZ);
        call(m, s.expo_setter_fn, &[new as u32])?;
        let exp_b = exp_backup.unwrap_or(&b0);
        let got = (
            m.rd(s.nv_cur, SZ) == exp_cur,
            m.rd(s.nv_backup, SZ) == exp_b,
            seq(),
            (m.u8(s.nv_expo), m.u8(s.expo_shadow), m.u8(s.expo_prev)),
            outside(m.cpu.write_log(), &[nv, csr, ettr_r, dfs_r, sh, s.lv_dirty]),
        );
        r.eq(got, (true, true, exp_seq.to_vec(), (new, new, old), vec![]), format!("setter {label}"));
        Ok(())
    };

    m.wr(s.nv_backup, &pat(0x70, 0));
    let s3 = slot_rd(&m, 3);
    trans(&mut m, r, "P->F1", 3, 9, &p_set, &s3, Some(&p_set), &["apply"])?;
    let mut edit = slot_rd(&m, 3);
    edit[5] ^= 0xFF;
    let s4 = slot_rd(&m, 4);
    trans(&mut m, r, "F1(edited)->F2", 9, 10, &edit, &s4, None, &["apply"])?;
    r.check(slot_rd(&m, 3) != edit, "F1 edits not written back to slot 3 without save");
    trans(&mut m, r, "F2->M", 10, 0, &s4, &p_set, None, &["apply", "still"])?;
    let s1 = slot_rd(&m, 1);
    trans(&mut m, r, "M->C2", 0, 6, &p_set, &s1, Some(&p_set), &["apply"])?;
    trans(&mut m, r, "C2->F2", 6, 10, &s1, &s4, None, &["apply"])?;
    let mut mark = s4.clone();
    mark[7] ^= 0x55;
    trans(&mut m, r, "F2->playback 8", 10, 8, &mark, &mark, None, &[])?;
    trans(&mut m, r, "playback 8->F2 (no reload)", 8, 10, &mark, &mark, None, &["apply"])?;
    trans(&mut m, r, "F2->Movie", 10, 4, &s4, &p_set, None, &["movie", "apply"])?;
    trans(&mut m, r, "Movie->F2", 4, 10, &p_set, &s4, Some(&p_set), &["apply"])?;
    let s0 = slot_rd(&m, 0);
    trans(&mut m, r, "F2->C1", 10, 5, &s4, &s0, None, &["apply"])?;
    trans(&mut m, r, "C1->P", 5, 3, &s0, &p_set, None, &["apply", "still"])?;
    trans(&mut m, r, "P->C1", 3, 5, &p_set, &s0, Some(&p_set), &["apply"])?;
    let s2 = slot_rd(&m, 2);
    trans(&mut m, r, "C3->Movie", 7, 4, &s2, &p_set, None, &["movie", "apply"])?;
    trans(&mut m, r, "P->M", 3, 0, &p_set, &p_set, None, &["still"])?;
    trans(&mut m, r, "M->Movie", 0, 4, &p_set, &p_set, None, &["movie"])?;
    m.w8(s.nv_expo, 9);
    m.w8(s.expo_shadow, 9);
    m.wr(s.nv_cur, &p_set);
    call(&mut m, s.expo_setter_fn, &[9])?;
    r.check(seq().is_empty() && m.rd(s.nv_cur, SZ) == p_set, "F1->F1 is a no-op");

    // Film FX + packed Focusing per-slot save / switch / backup-restore / global overlay & setup isolation
    let p_fx: [u8; FX_N] = [6, 1, 3, 2, 1, 0, 4, 2, 1, 6, 5, 1, 0x0D, 0x4E, 0x49, 0x0E];
    // seed non-zero global Live View & Setup bits: Center Mark=2 (0x80) + Focus Peaking Color=3 (0x03), LCD Wake Delay=1 (0x40) + Focus Peaking Level=2 (0x02), Zebra/Outer=0x3A
    m.w8(nv_peakcol, 0x83);
    m.w8(nv_peaksens, 0x42);
    m.w8(nv_zebralvl, 0x3A);
    let globals_of = |m: &Machine| -> (u8, u8, u8) {
        (m.u8(nv_peakcol) & !0x3C, m.u8(nv_peaksens) & !0x3C, m.u8(nv_zebralvl))
    };
    fx_wr(&mut m, &p_fx);
    m.w8(s.nv_expo, 3);
    m.w8(s.expo_shadow, 3);
    m.wr(s.nv_cur, &p_set);
    call(&mut m, s.expo_setter_fn, &[5])?; // P -> C1
    let c1_fx = fx_rd(&m);
    let g_c1 = globals_of(&m);
    call(&mut m, s.expo_setter_fn, &[10])?; // C1 -> F2
    let f2_fx = fx_rd(&m);
    let g_f2 = globals_of(&m);
    call(&mut m, s.expo_setter_fn, &[6])?; // F2 -> C2
    let c2_fx = fx_rd(&m);
    let g_c2 = globals_of(&m);
    call(&mut m, s.expo_setter_fn, &[9])?; // C2 -> F1
    let f1_fx = fx_rd(&m);
    call(&mut m, s.expo_setter_fn, &[8])?; // F1 -> playback
    let mut pb_fx = f1_fx;
    pb_fx[4] ^= 1;
    pb_fx[13] ^= 0x05;
    fx_wr(&mut m, &pb_fx);
    call(&mut m, s.expo_setter_fn, &[9])?; // playback -> F1 (keeps live edits)
    let f1_pb_fx = fx_rd(&m);
    call(&mut m, s.expo_setter_fn, &[3])?; // F1 -> P (restores pre-custom backup)
    let p_restored_fx = fx_rd(&m);
    let g_p = globals_of(&m);
    r.eq(
        (c1_fx, f2_fx, c2_fx, f1_fx, f1_pb_fx, p_restored_fx),
        (fx_slots[0], fx_slots[4], fx_slots[1], fx_slots[3], pb_fx, p_fx),
        "setter transitions save/restore film FX + Focusing across C1/F2/C2/F1, playback, and pre-custom backup",
    );
    r.eq(
        (g_c1, g_f2, g_c2, g_p),
        ((0x83, 0x42, 0x3A), (0x83, 0x42, 0x3A), (0x83, 0x42, 0x3A), (0x83, 0x42, 0x3A)),
        "global Live View (Center Mark, Focus Peaking Color/Level, Zebra Pattern, Outer Frame) and Setup (LCD Wake Delay) untouched across custom switches",
    );

    // Slot save / boot reload / compare
    for cursor in 0..5usize {
        m.w16(s.custom_state, cursor as u16);
        m.w16(s.custom_state + 2, 0);
        let cur = pat((0x80 + cursor * 8) as u8, (1 + cursor % 4) as u8);
        let fx_cur: [u8; FX_N] = core::array::from_fn(|k| ((cursor + k + 1) & 1) as u8);
        m.wr(s.nv_cur, &cur);
        fx_wr(&mut m, &fx_cur);
        let others: Vec<Vec<u8>> = (0..5).filter(|&i| i != cursor).map(|i| slot_rd(&m, i)).collect();
        let fx_others: Vec<[u8; FX_N]> = (0..5).filter(|&i| i != cursor).map(|i| fx_slot_rd(&m, i)).collect();
        call(&mut m, s.cust_scr_yes_fn, &[4, 0x12])?;
        let after_others: Vec<Vec<u8>> = (0..5).filter(|&i| i != cursor).map(|i| slot_rd(&m, i)).collect();
        let after_fx_others: Vec<[u8; FX_N]> = (0..5).filter(|&i| i != cursor).map(|i| fx_slot_rd(&m, i)).collect();
        r.check(
            slot_rd(&m, cursor) == cur
                && fx_slot_rd(&m, cursor) == fx_cur
                && after_others == others
                && after_fx_others == fx_others
                && outside(m.cpu.write_log(), &[nv, csr]).is_empty(),
            format!("save cursor {cursor} -> slot {cursor} + film FX only"),
        );
    }
    for mode in 0..11u32 {
        m.w8(s.nv_expo, mode as u8);
        m.wr(s.nv_cur, &p_set);
        fx_wr(&mut m, &p_fx);
        call(&mut m, b.sym("expo_boot_reload"), &[])?;
        let exp = slot_of(mode).map_or_else(|| p_set.clone(), |i| slot_rd(&m, i));
        let exp_fx = slot_of(mode).map_or(p_fx, |i| fx_slot_rd(&m, i));
        r.check(
            m.rd(s.nv_cur, SZ) == exp && fx_rd(&m) == exp_fx && outside(m.cpu.write_log(), &[nv, csr, ettr_r, dfs_r]).is_empty(),
            format!("boot reload mode {mode} -> slot {:?} + film FX", slot_of(mode)),
        );
    }
    for (i, mode) in [5u8, 6, 7, 9, 10].into_iter().enumerate() {
        m.w8(s.nv_expo, mode);
        let slot = slot_rd(&m, i);
        m.wr(s.nv_cur, &slot);
        let same = call(&mut m, s.slot_same_fn, &[i as u32])?;
        let mut d = slot;
        d[0x1C] ^= 1;
        m.wr(s.nv_cur, &d);
        let diff = call(&mut m, s.slot_same_fn, &[i as u32])?;
        r.check(same == 1 && diff == 0 && m.cpu.write_log().is_empty(), format!("compare slot {i}: same={same} diff={diff}"));
    }
    let ptrs: Vec<u32> = [0u32, 1, 2, 3, 4, 5, 0xFF]
        .into_iter()
        .map(|i| call(&mut m, b.sym("slot_ptr"), &[i]))
        .collect::<Result<_, _>>()?;
    r.eq(
        ptrs,
        vec![s.nv_slots, s.nv_slots + SZ as u32, s.nv_slots + 2 * SZ as u32, cs + 4, cs + 4 + SZ as u32, cs + 4, cs + 4],
        "slot_ptr(0..4) exact; out-of-range indices 5 & 0xff clamp to cs.slot[0]",
    );
    let mut oob_save_clean = true;
    for bad in [5u32, 0xFF] {
        call(&mut m, b.sym("slot_save"), &[bad])?;
        oob_save_clean &= m.cpu.write_log().is_empty();
    }
    r.check(oob_save_clean, "slot_save(5 / 0xff) performs zero writes");
    m.wr(s.nv_cur, &slot_rd(&m, 3));
    let oob_cmp = call(&mut m, s.slot_same_fn, &[5])?;
    r.check(
        oob_cmp == 1 && m.cpu.write_log().is_empty(),
        format!("compare slot 5 stays in bounds via clamped slot_ptr (ret={oob_cmp})"),
    );

    // LV widget 0x2E
    for mode in 0..11u32 {
        m.w8(s.nv_expo, mode as u8);
        m.w16(s.widget_vis_word, 0);
        m.run_slice(s.widget_vis_slice.0, s.widget_vis_slice.1, 10_000, STACK.1, &[(4, 0x1234)])?;
        r.eq(m.u16(s.widget_vis_word) == 0x1234, slot_of(mode).is_some(), format!("widget visible in mode {mode}"));
    }
    for mode in 0..11u32 {
        m.w8(s.nv_expo, mode as u8);
        let si = slot_of(mode);
        let mods: &[bool] = if si.is_some() { &[false, true] } else { &[false] };
        for &modified in mods {
            let mut cur = si.map_or_else(|| p_set.clone(), |i| slot_rd(&m, i));
            let fx_s = si.map_or(p_fx, |i| fx_slot_rd(&m, i));
            fx_wr(&mut m, &fx_s);
            if modified {
                cur[0x1C] ^= 1;
            }
            m.wr(s.nv_cur, &cur);
            call(&mut m, s.lv_widget_draw_fn, &[])?;
            let ids: Vec<u32> = calls.borrow().iter().filter(|c| c.0 == "icon").map(|c| c.1[0]).collect();
            let mut exp = Vec::new();
            if si.is_some() {
                exp.push(match mode {
                    5 => 0xB7,
                    6 => 0xB8,
                    7 => 0xB9,
                    9 => widget_icon + si4,
                    _ => widget_icon + si5,
                });
                if modified {
                    exp.push(0x2F);
                }
            }
            r.check(
                ids.get(1..).unwrap_or(&[]) == exp.as_slice() && m.cpu.write_log().is_empty(),
                format!("widget draw mode {mode} modified={modified}: icons {ids:#x?}"),
            );
        }
    }
    // film FX diff or Focusing diff triggers the modified dot (0x2F); global LV Overlay/Setup edits do NOT
    m.w8(s.nv_expo, 5);
    m.wr(s.nv_cur, &slot_rd(&m, 0));
    let mut fx_diff = fx_slot_rd(&m, 0);
    fx_diff[4] ^= 1; // flip NV_GRAIN
    fx_wr(&mut m, &fx_diff);
    call(&mut m, s.lv_widget_draw_fn, &[])?;
    let fx_ids: Vec<u32> = calls.borrow().iter().filter(|c| c.0 == "icon").map(|c| c.1[0]).collect();
    r.eq(fx_ids.get(1..).unwrap_or(&[]), &[0xB7, 0x2F], "widget draw C1: film FX edit shows modified dot 0x2F");

    let c1_saved = fx_slot_rd(&m, 0);
    fx_wr(&mut m, &c1_saved);
    // flip global bits (Center Mark, Focus Peaking Color/Level, LCD Wake Delay, Zebra Pattern) -> still unmodified
    m.w8(nv_peakcol, (m.u8(nv_peakcol) & 0x3C) | 0x41);
    m.w8(nv_peaksens, (m.u8(nv_peaksens) & 0x3C) | 0x43);
    m.w8(nv_zebralvl, 0x15);
    call(&mut m, s.lv_widget_draw_fn, &[])?;
    let g_ids: Vec<u32> = calls.borrow().iter().filter(|c| c.0 == "icon").map(|c| c.1[0]).collect();
    r.eq(g_ids.get(1..).unwrap_or(&[]), &[0xB7], "widget draw C1: global overlay/LCD Wake edit does NOT show modified dot");
    // flip Focusing bit -> shows modified dot 0x2F
    let mut foc_diff = c1_saved;
    foc_diff[13] ^= 0x80; // flip AF-S Priority
    fx_wr(&mut m, &foc_diff);
    call(&mut m, s.lv_widget_draw_fn, &[])?;
    let foc_ids: Vec<u32> = calls.borrow().iter().filter(|c| c.0 == "icon").map(|c| c.1[0]).collect();
    r.eq(foc_ids.get(1..).unwrap_or(&[]), &[0xB7, 0x2F], "widget draw C1: Focusing edit shows modified dot 0x2F");
    for mode in 0..11u32 {
        m.w8(s.nv_expo, mode as u8);
        call(&mut m, s.still_apply_sw_fn, &[])?;
        let got: Vec<&str> = calls.borrow().iter().map(|c| c.0).filter(|&n| n == "still" || n == "movie").collect();
        let exp: Vec<&str> = match mode { 4 => vec!["movie"], 8 => vec![], _ => vec!["still"] };
        r.eq(got, exp, format!("still-mode apply switch, mode {mode}"));
    }

    // Menu 0x05
    let t = call(&mut m, s.get_menu_table, &[5])?;
    r.eq(t, b.sym("m_5"), "Get_Menu_Table(0x05) -> m_5");
    let mut rows = Vec::new();
    for k in 0..16u32 {
        let w: [u32; 8] = core::array::from_fn(|i| m.u32(t + 32 * k + 4 * i as u32));
        if w.iter().all(|&x| x == 0) {
            break;
        }
        rows.push(w);
    }
    let st: Vec<[u32; 8]> = (0..8u32)
        .map(|k| core::array::from_fn(|i| b.img.u32(s.stock_expo_menu + 32 * k + 4 * i as u32)))
        .collect();
    r.check(rows.len() >= 8 && rows[..8] == st[..], "menu 0x05 rows 0..7 = stock");
    let c3 = st[7];
    for (k, (si, v, sid)) in [(si4, 9u32, "SID_F1"), (si5, 10u32, "SID_F2")].into_iter().enumerate() {
        let exp = [
            c3[0],
            0x0100_0000 | (b.cat("ICON_LABEL_L") + si),
            ((mode_icon + si) << 16) | (b.cat("ICON_LABEL_S") + si),
            (b.cat(sid) - 1) << 16,
            v,
            c3[5],
            c3[6],
            c3[7],
        ];
        r.eq(rows.get(8 + k).copied(), Some(exp), format!("menu 0x05 row {} (mode {v})", 8 + k));
    }
    r.eq(rows.len(), 10, "menu 0x05 row count");

    // MODE screen 23
    let ms = b.sym("mode_strip");
    let cells: Vec<(u32, u16, u16)> = (0..11u32)
        .map(|k| (m.u32(ms + 4 + 8 * k), m.u16(ms + 8 + 8 * k), m.u16(ms + 10 + 8 * k)))
        .collect();
    let exp_cells = vec![
        (4, 0xAF, 0), (0, 0xB0, 0), (1, 0xB1, 0), (2, 0xB2, 0), (3, 0xB3, 0),
        (5, 0xB4, 0), (6, 0xB5, 0), (7, 0xB6, 0),
        (9, (mode_icon + si4) as u16, 0), (10, (mode_icon + si5) as u16, 0), (0, 0, 0),
    ];
    r.eq(cells, exp_cells.clone(), "MODE strip cells");
    m.w8(s.nv_expo, 9);
    call(&mut m, s.mode_scr_draw_fn, &[])?;
    let xs: Vec<u32> = calls.borrow().iter().filter(|c| c.0 == "blit").map(|c| c.1[1]).collect();
    let ic: Vec<u32> = calls.borrow().iter().filter(|c| c.0 == "icon").map(|c| c.1[0]).collect();
    let exp_ic: Vec<u32> = exp_cells[..10].iter().map(|c| c.1 as u32).collect();
    r.eq(ic, exp_ic, "MODE draw fetches 10 icons in ring order");
    let exp_xs: Vec<u32> = (0..10).map(|k| 24 + 60 * k).collect();
    r.check(xs == exp_xs && xs.iter().copied().max().unwrap_or(0) + 51 <= 640, format!("MODE icon x {xs:?}"));
    r.eq(rects.borrow().clone(), vec![[20 + 60 * 8, 0x1B0, 60, 0x2E]], "MODE highlight on the F1 cell");
    r.eq(m.cpu.write_log().to_vec(), vec![], "MODE draw: no stray writes");

    let key = |m: &mut Machine, k: u32, cursor: u16, mode: u8| -> Result<(u16, Vec<u32>), String> {
        m.w16(ms, cursor);
        m.w8(s.nv_expo, mode);
        m.w8(s.expo_shadow, mode);
        let cur = if mode == 10 { slot_rd(m, 4) } else { p_set.clone() };
        m.wr(s.nv_cur, &cur);
        call(m, s.mode_scr_key_fn, &[k])?;
        let ps: Vec<u32> = calls.borrow().iter().filter(|c| c.0 == "prog_set").map(|c| c.1[0]).collect();
        Ok((m.u16(ms), ps))
    };
    r.eq(key(&mut m, 0x40, 7, 7)?, (8, vec![9]), "MODE key 0x40: C3 -> F1");
    r.eq(key(&mut m, 0x40, 8, 9)?, (9, vec![10]), "MODE key 0x40: F1 -> F2");
    r.eq(key(&mut m, 0x40, 9, 10)?, (0, vec![4]), "MODE key 0x40: F2 -> Movie (wrap)");
    r.eq(key(&mut m, 0x20, 0, 4)?, (9, vec![10]), "MODE key 0x20: Movie -> F2 (wrap)");
    r.eq(outside(m.cpu.write_log(), &[nv, csr, ettr_r, dfs_r, sh, s.lv_dirty, (ms, ms + 2)]), vec![], "MODE keys: no stray writes");

    m.w8(s.nv_expo, 10);
    m.w16(ms, 0);
    m.cpu.clear_write_log();
    m.run_slice(s.mode_scr_open_slice.0, s.mode_scr_open_slice.1, 10_000, STACK.1, &[])?;
    r.check(
        m.u16(ms) == 9 && outside(m.cpu.write_log(), &[(ms, ms + 2)]).is_empty(),
        format!("MODE open: cursor search finds F2 -> {}", m.u16(ms)),
    );

    // Custom Mode Setting screen 31
    let icons5 = [0xB4u16, 0xB5, 0xB6, (mode_icon + si4) as u16, (mode_icon + si5) as u16];
    let got_icons5: [u16; 5] = core::array::from_fn(|k| b.img.u16(b.sym("custom_icons") + (2 * k) as u32));
    r.eq(got_icons5, icons5, "Custom Mode Setting icon table");
    for cursor in 0..5u16 {
        m.w16(s.custom_state, cursor);
        m.w16(s.custom_state + 2, 0);
        call(&mut m, s.cust_scr_draw_fn, &[])?;
        let ids: Vec<u32> = calls.borrow().iter().filter(|c| c.0 == "icon").map(|c| c.1[0]).collect();
        let bl: Vec<u32> = calls.borrow().iter().filter(|c| c.0 == "blit").map(|c| c.1[1]).collect();
        let mut exp_ids = vec![0x96u32, 0x97];
        exp_ids.extend(icons5.iter().map(|&x| x as u32));
        let mut exp_bl = vec![1 + 120 * cursor as u32, 146 + 120 * cursor as u32];
        exp_bl.extend((0..5u32).map(|k| 54 + 120 * k));
        let ok = rects.borrow().as_slice() == [[20 + 120 * cursor, 0xBB, 120, 0x38]]
            && ids == exp_ids
            && bl == exp_bl
            && bl[..2].iter().all(|&x| x + 13 <= 640)
            && bl[2..].iter().all(|&x| x + 51 <= 640)
            && m.cpu.write_log().is_empty();
        r.check(ok, format!("Custom Mode Setting cursor {cursor}: box {:?} blit x {bl:?}", rects.borrow()));
    }
    m.w16(s.custom_state, 4);
    m.w16(s.custom_state + 2, 1);
    call(&mut m, s.cust_scr_draw_fn, &[])?;
    let ids: Vec<u32> = calls.borrow().iter().filter(|c| c.0 == "icon").map(|c| c.1[0]).collect();
    r.eq(ids, vec![mode_icon + si5], "confirm view shows the F2 icon");
    m.cpu.stop_write_log();
    Ok(true)
}
