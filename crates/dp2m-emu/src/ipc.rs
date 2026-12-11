//! single-source wire contract for M6M -> M5Slave `cmd 0x20` capture IPC (53 bytes: `0x00..0x35`)

pub const CMD20_STOCK_LEN: usize = 0x2E; // 46 B stock payload
pub const CMD20_LEN: usize = 0x35; // 53 B extended payload (`M_IPC_CMD20_LEN = 0x2035`)
pub const CMD20_CSUM_OFF: usize = 0x37; // uart checksum byte offset (`M_IPC_CMD20_CSUM = 0x2137`)
pub const CMD20_EXT_OFF: usize = 0x2E; // start of extended tail (`cmd[0x2E..0x35]`)
pub const CMD20_EXT_LEN: usize = CMD20_LEN - CMD20_EXT_OFF; // 7 B tail

pub const IQ_MAGIC_HI: u32 = 0x4951_0000; // "IQ\0\0" guard in SCRATCH_JOB_IQ / SCRATCH_IQ_ACTIVE

/// declarative bitfield entry in the canonical 53-byte `cmd 0x20` packet
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IpcFieldSpec {
    pub name: &'static str,
    pub byte_off: usize,
    pub bit_len: u8, // spans little-endian bytes when > 8
    pub lsb: u8,
    pub max_valid: u32,
    pub guard_zero: bool,
}

/// canonical `cmd 0x20` bit map (`0x05..=0x34`) shared across M6M producer, M5 consumer, and verifier;
/// `dr_fit` & `dr_knee`/`dr_shape`/`dr_limit` carry DR+ (IQ word bit 8 & [15:9])
pub const CMD20_FIELDS: &[IpcFieldSpec] = &[
    IpcFieldSpec { name: "packed_mode", byte_off: 0x05, bit_len: 8, lsb: 0, max_valid: 233, guard_zero: false },
    IpcFieldSpec { name: "cs", byte_off: 0x06, bit_len: 2, lsb: 0, max_valid: 2, guard_zero: false },
    IpcFieldSpec { name: "fx", byte_off: 0x06, bit_len: 3, lsb: 2, max_valid: 7, guard_zero: false },
    IpcFieldSpec { name: "fill", byte_off: 0x06, bit_len: 2, lsb: 5, max_valid: 3, guard_zero: false },
    IpcFieldSpec { name: "no_paper", byte_off: 0x06, bit_len: 1, lsb: 7, max_valid: 1, guard_zero: false },
    IpcFieldSpec { name: "adobe_bit", byte_off: 0x0C, bit_len: 1, lsb: 0, max_valid: 1, guard_zero: false },
    IpcFieldSpec { name: "crop", byte_off: 0x0C, bit_len: 3, lsb: 1, max_valid: 6, guard_zero: false },
    IpcFieldSpec { name: "grain_lvl", byte_off: 0x0C, bit_len: 2, lsb: 4, max_valid: 3, guard_zero: false },
    IpcFieldSpec { name: "halo_lvl", byte_off: 0x0C, bit_len: 2, lsb: 6, max_valid: 3, guard_zero: false },
    IpcFieldSpec { name: "stock_flag", byte_off: 0x23, bit_len: 1, lsb: 0, max_valid: 1, guard_zero: false },
    IpcFieldSpec { name: "hdf_lvl", byte_off: 0x23, bit_len: 2, lsb: 1, max_valid: 3, guard_zero: false },
    IpcFieldSpec { name: "rsvd_23_3", byte_off: 0x23, bit_len: 1, lsb: 3, max_valid: 0, guard_zero: true },
    IpcFieldSpec { name: "strength", byte_off: 0x23, bit_len: 4, lsb: 4, max_valid: 10, guard_zero: false },
    IpcFieldSpec { name: "quartz_date", byte_off: 0x2E, bit_len: 19, lsb: 0, max_valid: 0x7_FFFF, guard_zero: false },
    IpcFieldSpec { name: "vig_mode", byte_off: 0x30, bit_len: 2, lsb: 3, max_valid: 3, guard_zero: false },
    IpcFieldSpec { name: "rsvd_30_5", byte_off: 0x30, bit_len: 1, lsb: 5, max_valid: 0, guard_zero: true },
    IpcFieldSpec { name: "afn_dist", byte_off: 0x30, bit_len: 1, lsb: 6, max_valid: 1, guard_zero: false },
    IpcFieldSpec { name: "guard_30_7", byte_off: 0x30, bit_len: 1, lsb: 7, max_valid: 0, guard_zero: true },
    IpcFieldSpec { name: "chroma_nr", byte_off: 0x31, bit_len: 2, lsb: 0, max_valid: 3, guard_zero: false },
    IpcFieldSpec { name: "luma_nr", byte_off: 0x31, bit_len: 2, lsb: 2, max_valid: 3, guard_zero: false },
    IpcFieldSpec { name: "sharpness", byte_off: 0x31, bit_len: 2, lsb: 4, max_valid: 3, guard_zero: false },
    IpcFieldSpec { name: "dr_shift", byte_off: 0x31, bit_len: 2, lsb: 6, max_valid: 2, guard_zero: false },
    IpcFieldSpec { name: "dr_fit", byte_off: 0x32, bit_len: 1, lsb: 0, max_valid: 1, guard_zero: false },
    IpcFieldSpec { name: "guard_32_hi", byte_off: 0x32, bit_len: 7, lsb: 1, max_valid: 0, guard_zero: true },
    IpcFieldSpec { name: "roll_q", byte_off: 0x33, bit_len: 6, lsb: 0, max_valid: 0x3F, guard_zero: false },
    IpcFieldSpec { name: "guard_33_hi", byte_off: 0x33, bit_len: 2, lsb: 6, max_valid: 0, guard_zero: true },
    IpcFieldSpec { name: "dr_knee", byte_off: 0x34, bit_len: 3, lsb: 0, max_valid: 7, guard_zero: false },
    IpcFieldSpec { name: "dr_shape", byte_off: 0x34, bit_len: 2, lsb: 3, max_valid: 3, guard_zero: false },
    IpcFieldSpec { name: "dr_limit", byte_off: 0x34, bit_len: 2, lsb: 5, max_valid: 3, guard_zero: false },
    IpcFieldSpec { name: "guard_34_7", byte_off: 0x34, bit_len: 1, lsb: 7, max_valid: 0, guard_zero: true },
];

/// typed representation of the 7-byte extended `cmd 0x20` tail (`cmd[0x2E..=0x34]`)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cmd20Ext {
    pub quartz_fmt: u8,   // 0=Off, 1..=4 valid formats
    pub quartz_year: u8,  // 0..=127 (offset from 2000; 0 when quartz_fmt==0)
    pub quartz_month: u8, // 1..=12 when quartz_fmt!=0, else 0
    pub quartz_day: u8,   // 1..=31 when quartz_fmt!=0, else 0
    pub vignette: u8,     // 0=Off, 1..=3=+1..+3 radial lift
    pub lens_dist: bool,  // radial lens distortion correction enable
    pub chroma_nr: u8,    // 0..=3
    pub luma_nr: u8,      // 0..=3
    pub sharpness: u8,    // 0..=3
    pub dr_shift: u8,     // 0=Off, 1=DR200, 2=DR400 (the + variants add dr_fit)
    pub dr_fit: bool,     // DR+ shoulder fitted to the curve's white point (DR100+ when dr_shift == 0)
    pub dr_params: u8,    // DR+ shoulder params 0..=0x7F: [2:0] knee, [4:3] shape, [6:5] highlight limit
    pub roll_q: i8,       // signed 6-bit auto-horizon roll (-31..=+31; -32 reserved)
}

impl Cmd20Ext {
    /// validate every field against the locked `cmd[0x2E..=0x34]` wire contract
    pub fn validate(&self) -> Result<(), String> {
        if self.quartz_fmt > 4 {
            return Err(format!("invalid quartz_fmt {} (must be 0..=4)", self.quartz_fmt));
        }
        if self.quartz_fmt == 0 {
            if self.quartz_year != 0 || self.quartz_month != 0 || self.quartz_day != 0 {
                return Err(format!(
                    "quartz_fmt=0 must carry zero date fields, got ({}, {}, {})",
                    self.quartz_year, self.quartz_month, self.quartz_day
                ));
            }
        } else {
            if self.quartz_year > 127 {
                return Err(format!("invalid quartz_year {} (must be 0..=127)", self.quartz_year));
            }
            if !(1..=12).contains(&self.quartz_month) {
                return Err(format!("invalid quartz_month {} (must be 1..=12)", self.quartz_month));
            }
            if !(1..=31).contains(&self.quartz_day) {
                return Err(format!("invalid quartz_day {} (must be 1..=31)", self.quartz_day));
            }
        }
        if self.vignette > 3 {
            return Err(format!("invalid vignette {} (must be 0..=3)", self.vignette));
        }
        if self.chroma_nr > 3 {
            return Err(format!("invalid chroma_nr {} (must be 0..=3)", self.chroma_nr));
        }
        if self.luma_nr > 3 {
            return Err(format!("invalid luma_nr {} (must be 0..=3)", self.luma_nr));
        }
        if self.sharpness > 3 {
            return Err(format!("invalid sharpness {} (must be 0..=3)", self.sharpness));
        }
        if self.dr_shift > 2 {
            return Err(format!("invalid dr_shift {} (must be 0..=2)", self.dr_shift));
        }
        if self.dr_params > 0x7F {
            return Err(format!("invalid dr_params {:#04x} (must be 0..=0x7F)", self.dr_params));
        }
        if !(-31..=31).contains(&self.roll_q) {
            return Err(format!("invalid roll_q {} (must be -31..=+31)", self.roll_q));
        }
        Ok(())
    }

    /// packed 19-bit quartz date word (0 when `quartz_fmt == 0`)
    pub const fn quartz_word(&self) -> u32 {
        if self.quartz_fmt == 0 {
            0
        } else {
            (self.quartz_fmt as u32)
                | ((self.quartz_year as u32) << 3)
                | ((self.quartz_month as u32) << 10)
                | ((self.quartz_day as u32) << 14)
        }
    }

    /// packed 8-bit `cmd[0x31]` IQ byte
    pub const fn iq_byte(&self) -> u8 {
        (self.chroma_nr & 3)
            | ((self.luma_nr & 3) << 2)
            | ((self.sharpness & 3) << 4)
            | ((self.dr_shift & 3) << 6)
    }

    /// packed 6-bit two's complement `roll_q` (`cmd[0x33][5:0]`)
    pub const fn roll_bits(&self) -> u8 {
        (self.roll_q as u8) & 0x3F
    }

    /// pack into the 7-byte tail `cmd[0x2E..=0x34]`
    pub fn to_ext_bytes(&self) -> Result<[u8; CMD20_EXT_LEN], String> {
        self.validate()?;
        let qword = self.quartz_word()
            | (u32::from(self.vignette) << 19)
            | (u32::from(self.lens_dist) << 22);
        Ok([
            (qword & 0xFF) as u8,
            ((qword >> 8) & 0xFF) as u8,
            ((qword >> 16) & 0xFF) as u8,
            self.iq_byte(),
            u8::from(self.dr_fit), // [0] dr_fit, [7:1] guard_32_hi = 0
            self.roll_bits(),
            self.dr_params, // [6:0] DR+ params, [7] guard_34_7 = 0
        ])
    }

    /// unpack and strictly validate the 7-byte tail `cmd[0x2E..=0x34]`
    pub fn from_ext_bytes(ext: &[u8; CMD20_EXT_LEN]) -> Result<Self, String> {
        let c30 = ext[2];
        if c30 & 0x80 != 0 {
            return Err(format!("guard_30_7 violated: cmd[0x30]={c30:#04x}"));
        }
        if c30 & 0x20 != 0 {
            return Err(format!("rsvd_30_5 violated: cmd[0x30]={c30:#04x}"));
        }
        let c31 = ext[3];
        let c32 = ext[4];
        if c32 > 1 {
            return Err(format!("guard_32_hi violated: cmd[0x32]={c32:#04x}"));
        }
        let c33 = ext[5];
        if c33 & 0xC0 != 0 {
            return Err(format!("guard_33_hi violated: cmd[0x33]={c33:#04x}"));
        }
        if c33 == 0x20 {
            return Err("reserved roll_q=-32 (cmd[0x33]=0x20) rejected".into());
        }
        let c34 = ext[6];
        if c34 & 0x80 != 0 {
            return Err(format!("guard_34_7 violated: cmd[0x34]={c34:#04x}"));
        }

        let qword = u32::from(ext[0]) | (u32::from(ext[1]) << 8) | (u32::from(c30) << 16);
        let q19 = qword & 0x7_FFFF;
        let quartz_fmt = (q19 & 7) as u8;
        let quartz_year = ((q19 >> 3) & 0x7F) as u8;
        let quartz_month = ((q19 >> 10) & 0x0F) as u8;
        let quartz_day = ((q19 >> 14) & 0x1F) as u8;
        let vignette = ((qword >> 19) & 3) as u8;
        let lens_dist = ((qword >> 22) & 1) != 0;

        let chroma_nr = c31 & 3;
        let luma_nr = (c31 >> 2) & 3;
        let sharpness = (c31 >> 4) & 3;
        let dr_shift = (c31 >> 6) & 3;
        let roll_q = ((c33 << 2) as i8) >> 2;

        let out = Self {
            quartz_fmt,
            quartz_year,
            quartz_month,
            quartz_day,
            vignette,
            lens_dist,
            chroma_nr,
            luma_nr,
            sharpness,
            dr_shift,
            dr_fit: c32 != 0,
            dr_params: c34,
            roll_q,
        };
        out.validate()?;
        Ok(out)
    }
}

/// pack `Cmd20Ext` into `cmd[0x2E..0x35]`
pub fn pack_ext(ext: &Cmd20Ext, cmd: &mut [u8]) -> Result<(), String> {
    if cmd.len() < CMD20_LEN {
        return Err(format!("cmd buffer too short: {} < {CMD20_LEN}", cmd.len()));
    }
    let tail = ext.to_ext_bytes()?;
    cmd[CMD20_EXT_OFF..CMD20_LEN].copy_from_slice(&tail);
    Ok(())
}

/// unpack and strictly validate `cmd[0x2E..0x35]` from a `cmd 0x20` packet
pub fn unpack_ext(cmd: &[u8]) -> Result<Cmd20Ext, String> {
    if cmd.len() < CMD20_LEN {
        return Err(format!("cmd buffer too short: {} < {CMD20_LEN}", cmd.len()));
    }
    let tail: &[u8; CMD20_EXT_LEN] = cmd[CMD20_EXT_OFF..CMD20_LEN]
        .try_into()
        .map_err(|_| "cmd extension slice length mismatch".to_owned())?;
    Cmd20Ext::from_ext_bytes(tail)
}

/// validate all reserved/guard bits across a full M6M-produced 53-byte `cmd 0x20` packet
pub fn validate_cmd20_wire(cmd: &[u8]) -> Result<Cmd20Ext, String> {
    if cmd.len() < CMD20_LEN {
        return Err(format!("cmd buffer too short: {} < {CMD20_LEN}", cmd.len()));
    }
    if cmd[0x23] & 0x08 != 0 {
        return Err(format!("rsvd_23_3 violated: cmd[0x23]={:#04x}", cmd[0x23]));
    }
    if (cmd[0x23] >> 4) > 10 {
        return Err(format!("strength out of range: cmd[0x23]={:#04x}", cmd[0x23]));
    }
    if ((cmd[0x0C] >> 1) & 7) > 6 {
        return Err(format!("crop out of range: cmd[0x0C]={:#04x}", cmd[0x0C]));
    }
    unpack_ext(cmd)
}

/// exact M5 `ipc_unpack_ext` + `iq_ipc_ext` decoded state (including fail-closed sanitization on corrupt wire bytes)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct M5DecodedCmd20 {
    pub slot_cm: u32,
    pub slot_p1d: u32,
    pub job_flag15: u8,
    pub quartz_word: u32,
    pub job_iq: u32,
}

impl M5DecodedCmd20 {
    /// exact `afn_key = (slot_p1d >> 24) & !2` consumed by `hooks/afn.fr80` (with `-32` rejected)
    pub const fn afn_key(&self) -> u32 {
        let mut key = (self.slot_p1d >> 24) & 0xFD;
        if (key >> 2) == 0x20 {
            key &= 1;
        }
        key
    }

    /// decoded vignette mode `0..=3` consumed by `hooks/sgain.fr80`
    pub const fn vig_mode(&self) -> u32 {
        let v = (self.slot_p1d >> 21) & 7;
        if v <= 3 { v } else { 0 }
    }

    /// decoded `dr_shift` (`0..=2`) latched from `SCRATCH_JOB_IQ` by `hooks/iq.fr80`
    pub const fn dr_shift(&self) -> u32 {
        if (self.job_iq >> 16) != (IQ_MAGIC_HI >> 16) {
            return 0;
        }
        let d = (self.job_iq >> 6) & 3;
        if d <= 2 { d } else { 0 }
    }

    /// decoded DR+ fit flag (IQ word bit 8)
    pub const fn dr_fit(&self) -> bool {
        (self.job_iq >> 16) == (IQ_MAGIC_HI >> 16) && (self.job_iq >> 8) & 1 != 0
    }

    /// decoded DR+ shoulder params (IQ word bits [15:9])
    pub const fn dr_params(&self) -> u32 {
        if (self.job_iq >> 16) != (IQ_MAGIC_HI >> 16) {
            return 0;
        }
        (self.job_iq >> 9) & 0x7F
    }
}

/// reference oracle matching M5 `hooks/exif.fr80:ipc_unpack_ext` + `hooks/iq.fr80:iq_ipc_ext` bit-for-bit
pub fn m5_expected_decode(cmd: &[u8; CMD20_LEN], prev_cm: u32, prev_p1d: u32) -> M5DecodedCmd20 {
    let slot_cm = if cmd[5] >= 9 { u32::from(cmd[5]) } else { prev_cm };
    let mut p1d = if cmd[6] != 0 { u32::from(cmd[6]) } else { prev_p1d & 0xFF };
    p1d |= u32::from((cmd[0x0C] >> 1) & 0x7F) << 8;
    let raw_str = cmd[0x23] >> 4;
    if raw_str <= 10 {
        p1d |= u32::from(raw_str) << 15;
    }
    p1d |= u32::from((cmd[0x23] >> 1) & 3) << 19;

    let qword = u32::from(cmd[0x2E]) | (u32::from(cmd[0x2F]) << 8) | (u32::from(cmd[0x30]) << 16);
    let mut quartz_word = 0u32;
    if (qword >> 23) == 0 && ((qword >> 19) & 7) <= 3 {
        p1d |= ((qword >> 19) & 3) << 21;
        p1d |= ((qword >> 22) & 1) << 24;
        let q19 = qword & 0x7_FFFF;
        let fmt = q19 & 7;
        let mo = (q19 >> 10) & 0xF;
        let day = (q19 >> 14) & 0x1F;
        if (1..=4).contains(&fmt) && (1..=12).contains(&mo) && day >= 1 {
            quartz_word = q19;
        }
    }

    // IQ word: [7:0] = cmd[0x31], [8] = DR+ fit (cmd[0x32] bit 0), [15:9] = DR+ params (cmd[0x34] [6:0]);
    // cmd[0x30] bit 7 or cmd[0x32] > 1 zero the word, dr_shift 3 clears shift & fit, cmd[0x34] bit 7 drops the params
    let iq_word = if (cmd[0x30] & 0x80) != 0 {
        0u32
    } else {
        let r33 = cmd[0x33];
        if (r33 & 0xC0) == 0 && r33 != 0x20 {
            p1d |= u32::from(r33) << 26;
        }
        if cmd[0x32] > 1 {
            0u32
        } else {
            let mut w = u32::from(cmd[0x31]) | (u32::from(cmd[0x32]) << 8);
            if (w >> 6) & 3 == 3 {
                w &= 0x3F;
            }
            if cmd[0x34] <= 0x7F {
                w |= u32::from(cmd[0x34]) << 9;
            }
            w
        }
    };

    M5DecodedCmd20 {
        slot_cm,
        slot_p1d: p1d,
        job_flag15: cmd[0x23] & 1,
        quartz_word,
        job_iq: IQ_MAGIC_HI | iq_word,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_unpack_roundtrip_all_boundaries_and_signed_roll() {
        // sweep every signed roll_q in -31..=+31
        for rq in -31i8..=31 {
            let ext = Cmd20Ext {
                quartz_fmt: 4,
                quartz_year: 127,
                quartz_month: 12,
                quartz_day: 31,
                vignette: 3,
                lens_dist: true,
                chroma_nr: 3,
                luma_nr: 2,
                sharpness: 1,
                dr_shift: 2,
                dr_fit: rq & 1 != 0,
                dr_params: (rq as u8) & 0x7F,
                roll_q: rq,
            };
            let mut cmd = [0u8; CMD20_LEN];
            pack_ext(&ext, &mut cmd).expect("valid ext must pack");
            assert_eq!(cmd[0x30] & 0xA0, 0, "cmd[0x30] guard bits must stay 0");
            assert_eq!(cmd[0x32], u8::from(ext.dr_fit), "cmd[0x32] carries only the DR+ fit bit");
            assert_eq!(cmd[0x33] & 0xC0, 0, "cmd[0x33] guard bits must stay 0");
            assert_ne!(cmd[0x33], 0x20, "cmd[0x33] must never encode -32");
            assert_eq!(cmd[0x34], ext.dr_params, "cmd[0x34] carries the DR+ params with bit 7 clear");
            let got = unpack_ext(&cmd).expect("valid packet must unpack");
            assert_eq!(got, ext, "roundtrip mismatch for roll_q={rq}");

            let dec = m5_expected_decode(&cmd, 3, 1);
            let decoded_rq = (((dec.slot_p1d >> 26) as u8) << 2) as i8 >> 2;
            assert_eq!(decoded_rq, rq, "M5 sign-extended roll_q mismatch");
            assert_eq!(dec.vig_mode(), 3);
            assert_eq!(dec.dr_shift(), 2);
            assert_eq!(dec.dr_fit(), ext.dr_fit);
            assert_eq!(dec.dr_params(), u32::from(ext.dr_params));
            assert_eq!(dec.quartz_word, ext.quartz_word());
        }

        // quartz_fmt == 0 requires zero date fields; formats 1..=4 accept 2000-01-01..2127-12-31
        let off = Cmd20Ext { vignette: 1, lens_dist: false, ..Cmd20Ext::default() };
        let mut cmd = [0u8; CMD20_LEN];
        pack_ext(&off, &mut cmd).unwrap();
        assert_eq!(unpack_ext(&cmd).unwrap(), off);
        for fmt in 1u8..=4 {
            for (y, m, d) in [(0, 1, 1), (26, 12, 8), (127, 12, 31)] {
                let ext = Cmd20Ext {
                    quartz_fmt: fmt,
                    quartz_year: y,
                    quartz_month: m,
                    quartz_day: d,
                    ..Cmd20Ext::default()
                };
                pack_ext(&ext, &mut cmd).unwrap();
                assert_eq!(unpack_ext(&cmd).unwrap(), ext);
            }
        }
    }

    #[test]
    fn rejects_invalid_field_bounds_and_guard_bits() {
        // out-of-range struct fields
        let bad_cases = [
            Cmd20Ext { quartz_fmt: 5, quartz_month: 1, quartz_day: 1, ..Cmd20Ext::default() },
            Cmd20Ext { quartz_fmt: 0, quartz_year: 1, ..Cmd20Ext::default() },
            Cmd20Ext { quartz_fmt: 1, quartz_year: 128, quartz_month: 1, quartz_day: 1, ..Cmd20Ext::default() },
            Cmd20Ext { quartz_fmt: 1, quartz_month: 0, quartz_day: 1, ..Cmd20Ext::default() },
            Cmd20Ext { quartz_fmt: 1, quartz_month: 13, quartz_day: 1, ..Cmd20Ext::default() },
            Cmd20Ext { quartz_fmt: 1, quartz_month: 1, quartz_day: 0, ..Cmd20Ext::default() },
            Cmd20Ext { quartz_fmt: 1, quartz_month: 1, quartz_day: 32, ..Cmd20Ext::default() },
            Cmd20Ext { vignette: 4, ..Cmd20Ext::default() },
            Cmd20Ext { chroma_nr: 4, ..Cmd20Ext::default() },
            Cmd20Ext { luma_nr: 4, ..Cmd20Ext::default() },
            Cmd20Ext { sharpness: 4, ..Cmd20Ext::default() },
            Cmd20Ext { dr_shift: 3, ..Cmd20Ext::default() },
            Cmd20Ext { dr_params: 0x80, ..Cmd20Ext::default() },
            Cmd20Ext { roll_q: -32, ..Cmd20Ext::default() },
            Cmd20Ext { roll_q: 32, ..Cmd20Ext::default() },
        ];
        for bad in bad_cases {
            assert!(bad.validate().is_err(), "expected validation failure for {bad:?}");
        }

        // wire guard-bit flips must all be rejected by unpack_ext
        let base_ext = Cmd20Ext {
            quartz_fmt: 2,
            quartz_year: 26,
            quartz_month: 12,
            quartz_day: 8,
            vignette: 2,
            lens_dist: true,
            chroma_nr: 1,
            luma_nr: 2,
            sharpness: 3,
            dr_shift: 1,
            dr_fit: true,
            dr_params: 0x5A,
            roll_q: -17,
        };
        let mut valid_cmd = [0u8; CMD20_LEN];
        pack_ext(&base_ext, &mut valid_cmd).unwrap();
        assert!(validate_cmd20_wire(&valid_cmd).is_ok());

        for (off, mask, desc) in [
            (0x30usize, 0x20u8, "cmd[0x30] bit 5"),
            (0x30, 0x80, "cmd[0x30] bit 7"),
            (0x31, 0xC0, "cmd[0x31] dr_shift=3"),
            (0x32, 0x02, "cmd[0x32] bit 1"),
            (0x32, 0x80, "cmd[0x32] bit 7"),
            (0x33, 0x40, "cmd[0x33] bit 6"),
            (0x33, 0x80, "cmd[0x33] bit 7"),
            (0x34, 0x80, "cmd[0x34] bit 7"),
        ] {
            let mut bad = valid_cmd;
            bad[off] |= mask;
            assert!(unpack_ext(&bad).is_err(), "unpack_ext must reject {desc}");
        }

        // explicit roll_q == -32 (0x20) wire rejection & M5 fail-closed check
        let mut r32 = valid_cmd;
        r32[0x33] = 0x20;
        assert!(unpack_ext(&r32).is_err(), "unpack_ext must reject cmd[0x33]=0x20 (-32)");
        let dec = m5_expected_decode(&r32, 3, 1);
        assert_eq!(dec.slot_p1d >> 26, 0, "M5 must reject roll_q=-32 to 0");

        // cmd[0x30] bit 7 fails closed across quartz, vig, dist, roll, and IQ
        let mut g80 = valid_cmd;
        g80[0x30] |= 0x80;
        let dec80 = m5_expected_decode(&g80, 3, 1);
        assert_eq!(dec80.quartz_word, 0);
        assert_eq!(dec80.vig_mode(), 0);
        assert_eq!(dec80.afn_key(), 0);
        assert_eq!(dec80.job_iq, IQ_MAGIC_HI);

        // cmd[0x32] > 1 zeroes the IQ word; cmd[0x34] bit 7 drops only the DR+ params; dr_shift 3 drops shift and fit
        let ok = m5_expected_decode(&valid_cmd, 3, 1);
        assert!(ok.dr_fit() && ok.dr_params() == 0x5A && ok.dr_shift() == 1);
        let mut g32 = valid_cmd;
        g32[0x32] = 3;
        assert_eq!(m5_expected_decode(&g32, 3, 1).job_iq, IQ_MAGIC_HI);
        let mut g34 = valid_cmd;
        g34[0x34] |= 0x80;
        assert_eq!(m5_expected_decode(&g34, 3, 1).job_iq, ok.job_iq & !(0x7F << 9));
        let mut d3 = valid_cmd;
        d3[0x31] |= 0xC0;
        let dec3 = m5_expected_decode(&d3, 3, 1);
        assert!(!dec3.dr_fit() && dec3.dr_shift() == 0 && dec3.dr_params() == 0x5A);

        // validate_cmd20_wire also catches cmd[0x23] reserved bit 3 & strength > 10 & crop > 6
        let mut bad23 = valid_cmd;
        bad23[0x23] = 0x08;
        assert!(validate_cmd20_wire(&bad23).is_err());
        bad23[0x23] = 11 << 4;
        assert!(validate_cmd20_wire(&bad23).is_err());
        let mut bad0c = valid_cmd;
        bad0c[0x0C] = 7 << 1;
        assert!(validate_cmd20_wire(&bad0c).is_err());
    }

    #[test]
    fn field_specs_cover_valid_offsets_within_cmd20_len() {
        for spec in CMD20_FIELDS {
            let end_byte = spec.byte_off + usize::from(spec.lsb + spec.bit_len).div_ceil(8);
            assert!(end_byte <= CMD20_LEN, "field {} overflows CMD20_LEN", spec.name);
            if spec.guard_zero {
                assert_eq!(spec.max_valid, 0, "guard field {} must have max_valid=0", spec.name);
            }
        }
    }
}
