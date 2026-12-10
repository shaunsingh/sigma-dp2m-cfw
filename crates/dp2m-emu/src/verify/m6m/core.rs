use crate::image::{END, IPL_LEN};
use crate::machine::{Machine, SCRATCH, STACK};
use crate::stock;

use super::super::{Build, Report};

pub(super) fn check_invariants(b: &Build, r: &mut Report) {
    let s = b.img.stock();
    let fpga = b.img.fpga();
    let bss = b.img.bss();
    r.check(
        b.img.c78[..IPL_LEN] == b.stock.c78[..IPL_LEN],
        "IPL is stock",
    );
    r.check(
        b.img.rd(fpga.0, (fpga.1 - fpga.0) as usize)
            == b.stock.rd(fpga.0, (fpga.1 - fpga.0) as usize),
        "FPGA bitstream is stock",
    );
    r.check(
        b.img.rd(bss, (END - bss) as usize) == b.stock.rd(bss, (END - bss) as usize),
        ".bss tail is stock",
    );
    r.eq(
        b.img.u32(s.shared_literal.0),
        s.shared_literal.1,
        format!("shared literal {:#x} intact", s.shared_literal.0),
    );
    r.check(
        b.img.rd(
            s.live_screens.0,
            (s.live_screens.1 - s.live_screens.0) as usize,
        ) == b.stock.rd(
            s.live_screens.0,
            (s.live_screens.1 - s.live_screens.0) as usize,
        ),
        "live screens 52..55 intact",
    );
    let bss_end = b.sym("__bss_end");
    r.check(
        (0xA1C0_0000..=0xA1CC_0000).contains(&bss_end),
        format!("payload __bss_end ({bss_end:#x}) stays below D2AP applet arena 0xA1CC0000"),
    );
    r.eq(
        (b.img.u32(s.mpu_icache_word), b.img.u32(s.mpu_exec_word)),
        (0xE3A0_000C, 0xE380_0C06),
        "boot MPU Region 2 enables I-cache (c2=0xC) and Priv/User execute AP (c5.i R2=6)",
    );
    let mut m_boot = Machine::new(&b.img, 0);
    let bss_start = b.sym("__bss_start");
    let bss_len = (bss_end - bss_start) as usize;
    // poison payload .bss & guard sentinel above __bss_end, then rerun dp2m_itcm_boot
    m_boot.wr(bss_start, &vec![0xAA; bss_len]);
    m_boot.wr(bss_end, &[0x5A; 16]);
    stock::boot_itcm(&mut m_boot.cpu, b.img.s3(), s, STACK.1);
    let bss_zeroed = m_boot.rd(bss_start, bss_len).iter().all(|&x| x == 0);
    let guard_intact = m_boot.rd(bss_end, 16) == [0x5A; 16];
    let itcm_vma = b.sym("__itcm_vma") as usize;
    let itcm_end = b.sym("__itcm_end") as usize;
    let itcm_lma = (b.sym("__itcm_lma") - crate::arm9::SDRAM_BASE) as usize;
    let vec_off = (s.vector_source - crate::arm9::SDRAM_BASE) as usize;
    let itcm_len = itcm_end - itcm_vma;
    r.check(
        m_boot.cpu.mpu_r1_iap == Some(6)
            && m_boot.cpu.mpu_r1_dap == Some(6)
            && itcm_vma == 0x400
            && itcm_len > 0
            && bss_zeroed
            && guard_intact
            && m_boot.cpu.itcm()[..0x338] == b.stock.s3()[vec_off..vec_off + 0x338]
            && m_boot.cpu.itcm()[itcm_vma..itcm_end] == b.img.s3()[itcm_lma..itcm_lma + itcm_len],
        format!(
            "dp2m_itcm_boot: MPU R1 IAP={:?} DAP={:?}, stock vectors intact, copied {itcm_len} B ITCM, zeroed {bss_len} B .bss w/ intact guard",
            m_boot.cpu.mpu_r1_iap, m_boot.cpu.mpu_r1_dap,
        ),
    );
}

pub(super) fn check_rt(b: &Build, r: &mut Report) -> Result<(), String> {
    let mut m = Machine::new(&b.img, 0);
    let memset_fn = b.sym("memset");
    let aeabi_memset = b.sym("__aeabi_memset");
    let aeabi_memclr = b.sym("__aeabi_memclr");
    let memcpy_fn = b.sym("memcpy");
    let uidivmod = b.sym("__aeabi_uidivmod");

    // memset / __aeabi_memset / __aeabi_memclr across all 4 alignments & lengths 0..=131 with guard bytes
    let dst_base = SCRATCH + 0x100;
    let src_base = SCRATCH + 0x400;
    let mut ms_bad = Vec::new();
    for align in 0..4u32 {
        for n in 0..=131u32 {
            let d = dst_base + 16 + align;
            m.wr(dst_base, &[0xAAu8; 256]);
            let fill = ((n.wrapping_mul(37) ^ align.wrapping_mul(13)) & 0xFF) as u8;
            let (ret, _) =
                m.cpu
                    .call(memset_fn, &[d, u32::from(fill), n], &[], STACK.1, 200_000)?;
            let got = m.rd(dst_base, 256);
            let mut exp = [0xAAu8; 256];
            exp[(16 + align) as usize..(16 + align + n) as usize].fill(fill);
            if ret != d || got != exp {
                ms_bad.push((align, n, ret != d));
                break;
            }
        }
    }
    m.wr(dst_base, &[0xCCu8; 128]);
    m.cpu.call(
        aeabi_memset,
        &[dst_base + 5, 73, 0x5A],
        &[],
        STACK.1,
        200_000,
    )?;
    let mut ae_exp = [0xCCu8; 128];
    ae_exp[5..78].fill(0x5A);
    let ae_set_ok = m.rd(dst_base, 128) == ae_exp;
    m.cpu
        .call(aeabi_memclr, &[dst_base + 7, 67], &[], STACK.1, 200_000)?;
    ae_exp[7..74].fill(0);
    let ae_clr_ok = m.rd(dst_base, 128) == ae_exp;
    r.check(
        ms_bad.is_empty() && ae_set_ok && ae_clr_ok,
        format!("rt.S memset/aeabi_memset/memclr all alignments x 0..=131 B (bad={ms_bad:?})"),
    );

    // memcpy across all 16 (d%4, s%4) alignment pairs x lengths 0..=131 (aligned 32 B bursts + BE misaligned splice)
    let mut src_pat = [0u8; 256];
    for (i, b) in src_pat.iter_mut().enumerate() {
        *b = ((i as u32).wrapping_mul(73).wrapping_add(19) ^ (i as u32 >> 1)) as u8;
    }
    m.wr(src_base, &src_pat);
    let mut mc_bad = Vec::new();
    'outer: for da in 0..4u32 {
        for sa in 0..4u32 {
            for n in 0..=131u32 {
                let d = dst_base + 16 + da;
                let s = src_base + 16 + sa;
                m.wr(dst_base, &[0x55u8; 256]);
                let (ret, _) = m.cpu.call(memcpy_fn, &[d, s, n], &[], STACK.1, 200_000)?;
                let got = m.rd(dst_base, 256);
                let mut exp = [0x55u8; 256];
                exp[(16 + da) as usize..(16 + da + n) as usize]
                    .copy_from_slice(&src_pat[(16 + sa) as usize..(16 + sa + n) as usize]);
                if ret != d || got != exp {
                    mc_bad.push((da, sa, n, ret != d));
                    break 'outer;
                }
            }
        }
    }
    r.eq(
        mc_bad,
        vec![],
        "rt.S memcpy all 16 alignment pairs x 0..=131 B (aligned bursts & BE misaligned splice)",
    );

    // __aeabi_uidivmod: zero, small, equal, powers of 2, full 32-bit extremes, and 500 PRNG pairs
    let mut cases: Vec<(u32, u32)> = vec![
        (0, 1),
        (0, 0xFFFF_FFFF),
        (1, 1),
        (1, 2),
        (7, 3),
        (3, 7),
        (0xFFFF_FFFF, 1),
        (0xFFFF_FFFF, 2),
        (0xFFFF_FFFF, 3),
        (0xFFFF_FFFF, 0x7FFF_FFFF),
        (0xFFFF_FFFF, 0x8000_0000),
        (0xFFFF_FFFF, 0xFFFF_FFFF),
        (0x8000_0000, 3),
        (0x8000_0000, 0x8000_0000),
    ];
    for sh in 0..32u32 {
        cases.push((0xFFFF_FFFF, 1u32 << sh));
        cases.push((1u32 << sh, 1));
        cases.push(((1u32 << sh).wrapping_sub(1), (1u32 << sh).max(1)));
    }
    let mut rng = 0x1234_5678u32;
    for _ in 0..500 {
        rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let n = rng;
        rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let shift = (rng >> 27) & 31;
        let d = (rng >> shift).max(1);
        cases.push((n, d));
    }
    let mut div_bad = Vec::new();
    for (n, d) in cases {
        let (q, _) = m.cpu.call(uidivmod, &[n, d], &[], STACK.1, 20_000)?;
        let rem = m.cpu.r[1];
        if q != n / d || rem != n % d {
            div_bad.push((n, d, q, rem));
            break;
        }
    }
    let (q0, _) = m.cpu.call(uidivmod, &[12345, 0], &[], STACK.1, 20_000)?;
    r.check(div_bad.is_empty() && q0 == 0, format!("rt.S __aeabi_uidivmod: extremes, all shifts, 500 PRNG pairs & div-by-0 (bad={div_bad:?})"));

    // shift_plane_right across alignments, aligned/misaligned dx, and w=0 with guarded rows
    let spr_fn = b.sym("shift_plane_right");
    let mut spr_bad = Vec::new();
    'spr: for align in 0..4u32 {
        for w in [0u32, 1, 7, 8, 15, 16, 23, 33] {
            for dx in [0u32, 1, 3, 4, 6, 17] {
                let stride = 80u32;
                let h = 3u32;
                let mut buf = vec![0xEEu8; (stride * (h + 2)) as usize];
                for y in 0..h {
                    let row = ((y + 1) * stride + align) as usize;
                    for x in 0..w as usize {
                        buf[row + x] = ((y * 53 + x as u32 * 7 + align + 1) & 0xFF) as u8;
                    }
                }
                let mut exp = buf.clone();
                if dx > 0 {
                    for y in 0..h {
                        let row = ((y + 1) * stride + align) as usize;
                        exp.copy_within(row..row + w as usize, row + dx as usize);
                        exp[row..row + dx as usize].fill(0x80);
                    }
                }
                m.wr(dst_base, &buf);
                m.cpu.call(
                    spr_fn,
                    &[dst_base + stride + align, stride, w, h],
                    &[dx, 0xDEAD_0080],
                    STACK.1,
                    200_000,
                )?;
                if m.rd(dst_base, buf.len()) != exp {
                    spr_bad.push((align, w, dx));
                    break 'spr;
                }
            }
        }
    }
    r.eq(
        spr_bad,
        vec![],
        "rt.S shift_plane_right: all alignments x widths x dx with guarded rows",
    );

    // fill_argb across odd/even x, edge widths 0..=107, and dirty high halfword on stack arg
    let fill_fn = b.sym("fill_argb");
    let mut fa_bad = Vec::new();
    'fa: for (x, w, h) in [
        (0u32, 0u32, 2u32),
        (1, 1, 3),
        (0, 2, 2),
        (1, 2, 2),
        (0, 15, 2),
        (1, 15, 2),
        (0, 16, 2),
        (1, 16, 2),
        (0, 17, 2),
        (1, 17, 2),
        (0, 32, 2),
        (533, 107, 3),
        (10, 18, 0),
    ] {
        let rows = 5usize;
        let sentinel = [0xAAu8, 0x55];
        let mut init = Vec::with_capacity(rows * 640 * 2);
        for _ in 0..rows * 640 {
            init.extend_from_slice(&sentinel);
        }
        m.wr(stock::ARGB_FB, &init);
        let px = 0xF123u16;
        m.cpu.call(
            fill_fn,
            &[x, 1, w, h],
            &[0xDEAD_0000 | u32::from(px)],
            STACK.1,
            200_000,
        )?;
        let mut exp = init;
        for dy in 0..h as usize {
            for dx in 0..w as usize {
                let off = ((1 + dy) * 640 + x as usize + dx) * 2;
                exp[off..off + 2].copy_from_slice(&px.to_be_bytes());
            }
        }
        if m.rd(stock::ARGB_FB, exp.len()) != exp {
            fa_bad.push((x, w, h));
            break 'fa;
        }
    }
    r.eq(
        fa_bad,
        vec![],
        "arm/hud.S fill_argb: odd/even x x widths 0..=107 with dirty stack high halfword",
    );
    Ok(())
}
