//! SD Custom LUT pushed to the M5 over the link right before an SD LUT capture's cmd 0x20 (lut/lutpush.c); the
//! cmd 0x20 packed meanwhile names the push id when it went through

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::machine::SCRATCH;

use super::super::{Build, Report};
use super::packed_of;

const LP_CMD: u8 = 0x6C;
const LUT_LEN: usize = 0x1040;
const JOB: u32 = 2;
const MEM: u32 = 0xA300_0000;

fn crc32(d: &[u8]) -> u32 {
    !d.iter().fold(!0u32, |c, &b| (0..8).fold(c ^ u32::from(b), |c, _| (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())))
}

fn frame(payload: &[u8]) -> Vec<u8> {
    let mut f = vec![LP_CMD, payload.len() as u8];
    f.extend_from_slice(payload);
    f.push(f.iter().fold(0u8, |a, &b| a.wrapping_sub(b)));
    f
}

#[derive(Default)]
struct Link {
    frames: Vec<Vec<u8>>,
    // every send under link sem 0x17
    unlocked: usize,
    sem: i32,
    // (job, frames sent before it, lp_job_id ipc_pack sees)
    cmd20: Vec<(u32, usize, u8)>,
    mem: Vec<(char, u32)>,
    job_id_after: u8,
}

struct Case<'a> {
    cm: u32,
    lut_slot: u32,
    file: Option<&'a [u8]>,
    nack_at: Option<usize>,
    // M5 answers the header with F1: it already holds this LUT
    have: bool,
    no_mem: bool,
    // last push id before this one
    last: u8,
}

fn run_case(b: &Build, lut_slot_nv: u32, c: &Case) -> Result<Link, String> {
    let s = b.img.stock();
    let mut m = b.mach(0);
    m.load_nv_defaults();
    m.w8(lut_slot_nv, c.lut_slot as u8);
    let meta = SCRATCH + 0x1000;
    m.w8(meta + 0x1E, c.cm as u8);
    m.w32(s.cap_job_tbl + JOB * 0x6C + 0x64, meta - 0xF60);
    m.w8(b.sym("lp_last"), c.last);
    let job_id = b.sym("lp_job_id");

    let link = Rc::new(RefCell::new(Link::default()));
    let (no_mem, nack_at, have) = (c.no_mem, c.nack_at, c.have);
    {
        let l = Rc::clone(&link);
        m.stub_on(b.sym("stock_malloc"), move |cpu| {
            l.borrow_mut().mem.push(('m', cpu.r[0]));
            Some(if no_mem { 0 } else { MEM })
        });
    }
    {
        let l = Rc::clone(&link);
        m.stub_on(b.sym("stock_free"), move |cpu| {
            l.borrow_mut().mem.push(('f', cpu.r[0]));
            None
        });
    }
    for (name, d) in [("stock_wai_sem", 1), ("stock_sig_sem", -1)] {
        let l = Rc::clone(&link);
        m.stub_on(b.sym(name), move |cpu| {
            if cpu.r[0] == 0x17 {
                l.borrow_mut().sem += d;
            }
            Some(0)
        });
    }
    {
        let l = Rc::clone(&link);
        m.stub_on(b.sym("stock_m5_xfer"), move |cpu| {
            let (tx, n, rx) = (cpu.r[0], cpu.r[1] as usize, cpu.r[2]);
            let mut f = vec![0u8; n.min(512)];
            cpu.read_bytes(tx, &mut f);
            let mut l = l.borrow_mut();
            if l.sem != 1 {
                l.unlocked += 1;
            }
            let k = l.frames.len();
            l.frames.push(f);
            cpu.w8(rx, if nack_at == Some(k) { 0xF8 } else if have && k == 0 { 0xF1 } else { 0xF0 });
            Some(0)
        });
    }
    {
        let l = Rc::clone(&link);
        m.stub_on(b.sym("stock_m5_cmd20"), move |cpu| {
            let mut l = l.borrow_mut();
            let n = l.frames.len();
            l.cmd20.push((cpu.r[0], n, cpu.r8(job_id)));
            Some(2)
        });
    }
    let file = c.file.map(<[u8]>::to_vec);
    let path = format!("I:\\LUT{}.BIN", c.lut_slot);
    m.stub_on(b.sym("stock_mdf_open"), move |cpu| {
        Some(if file.is_some() && cpu.read_cstr(cpu.r[0], 32) == path { 5 } else { u32::MAX })
    });
    let file = c.file.map_or_else(Vec::new, <[u8]>::to_vec);
    m.stub_on(b.sym("stock_mdf_read"), move |cpu| {
        let n = (cpu.r[2] as usize).min(file.len());
        cpu.write_bytes(cpu.r[1], &file[..n]);
        cpu.w32(cpu.r[3], n as u32);
        Some(0)
    });
    m.stub(b.sym("stock_mdf_close"), Some(0));

    let ret = m.call(b.sym("lp_cmd20"), &[JOB])?;
    let after = m.u8(job_id);
    drop(m);
    if ret != 2 {
        return Err(format!("lp_cmd20 returned {ret}, not the stock cmd 0x20 result"));
    }
    let mut l = Rc::try_unwrap(link).map_err(|_| "link log still shared")?.into_inner();
    l.job_id_after = after;
    Ok(l)
}

pub(super) fn check_lut_push(b: &Build, r: &mut Report, lut_slot_nv: u32) -> Result<(), String> {
    let s = b.img.stock();
    let site = s.m5_cmd20_site + 2;
    r.eq(
        (b.stock.bl_target(site), b.img.bl_target(site)),
        (Some(b.sym("stock_m5_cmd20")), Some(b.sym("lp_cmd20"))),
        "SD LUT push: link task cmd 0x20 BL goes through lp_cmd20",
    );
    let Some(sd) = b.catalog.films.iter().find(|f| f.paper_cls == 3) else {
        return Err("no SD Custom LUT film in the catalog".into());
    };
    let lut: Vec<u8> = (0..LUT_LEN as u32).map(|i| ((i * 7) ^ (i >> 8)) as u8).collect();
    let crc = crc32(&lut).to_le_bytes();
    let slot_of = |p: u32| {
        let nv = BTreeMap::from([("lut_slot", p)]);
        packed_of(sd, &nv) - 190
    };
    let whole = |slot: u8, id: u8| {
        let mut v = vec![frame(&[&[slot, 0][..], &crc, &[id]].concat())];
        v.extend(lut.chunks(240).enumerate().map(|(k, c)| frame(&[&[slot, k as u8 + 1][..], c].concat())));
        v
    };
    let s3 = slot_of(3) as u8;
    let other = b.catalog.films.iter().find(|f| f.paper_cls == 0).map_or(3, |f| f.cm);
    let base = Case { cm: sd.cm, lut_slot: 3, file: Some(&lut), nack_at: None, have: false, no_mem: false, last: 0 };
    // (what, case, frames, malloc'd, id the cmd 0x20 names)
    let cases = [
        ("file on card", Case { ..base }, whole(s3, 1), true, 1),
        ("M5 already has it", Case { have: true, last: 41, ..base }, whole(s3, 42)[..1].to_vec(), true, 42),
        ("id wraps", Case { last: 120, ..base }, whole(s3, 1), true, 1),
        ("id 120", Case { last: 119, ..base }, whole(s3, 120), true, 120),
        ("header refused", Case { nack_at: Some(0), ..base }, whole(s3, 1)[..1].to_vec(), true, 0),
        ("no file", Case { lut_slot: 6, file: None, ..base }, vec![], true, 0),
        ("short file", Case { file: Some(&lut[..100]), ..base }, vec![], true, 0),
        ("chunk 5 refused", Case { nack_at: Some(5), ..base }, whole(s3, 1)[..6].to_vec(), true, 0),
        ("no memory", Case { no_mem: true, ..base }, vec![], false, 0),
        ("not an SD LUT", Case { cm: other, ..base }, vec![], false, 0),
    ];
    for (what, c, want, mem, id) in cases {
        let l = run_case(b, lut_slot_nv, &c)?;
        let sizes_ok = l.frames.iter().all(|f| f.len() <= 256 && f.len() == usize::from(f[1]) + 3);
        r.eq(
            (&l.frames, sizes_ok, l.unlocked, l.sem, &l.cmd20, l.job_id_after),
            (&want, true, 0, 0, &vec![(JOB, want.len(), id)], 0),
            format!("SD LUT push, {what}: frames, link sem 0x17 held per send, then stock cmd 0x20 naming push {id}"),
        );
        let ptr = if c.no_mem { 0 } else { MEM };
        let mem_ok = match l.mem.as_slice() {
            [] => !mem,
            [('m', _)] => c.no_mem,
            [('m', n), ('f', p)] => mem && *n >= LUT_LEN as u32 + 6144 && *p == ptr,
            _ => false,
        };
        r.check(mem_ok, format!("SD LUT push, {what}: buffer + 6 KB stack malloc'd once and freed ({:?})", l.mem));
    }
    Ok(())
}
