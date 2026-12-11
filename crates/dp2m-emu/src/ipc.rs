//! single-source wire contract for M6M -> M5Slave `cmd 0x20` capture IPC (`0x00..0x35`)

pub const CMD20_LEN: usize = 0x35; // extended payload (`M_IPC_CMD20_LEN = 0x2035`)
pub const CMD20_EXT_OFF: usize = 0x2E; // start of extended tail (`cmd[0x2E..0x35]`)
pub const CMD20_EXT_LEN: usize = CMD20_LEN - CMD20_EXT_OFF; // 7 B tail

pub const IQ_MAGIC_HI: u32 = 0x4951_0000; // "IQ\0\0" guard in SCRATCH_JOB_IQ / SCRATCH_IQ_ACTIVE

/// typed representation of the extended `cmd 0x20` tail (`cmd[0x2E..=0x34]`)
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
    pub dr_fit: bool,     // DR+ white-point fitted shoulder (DR100+ when dr_shift == 0)
    pub dr_params: u8,    // DR+ params 0..=0x7F: [2:0] knee, [4:3] shape, [6:5] highlight limit
    pub roll_q: i8,       // signed 6-bit auto-horizon roll (-31..=+31)
}

impl Cmd20Ext {
    /// validate every field against the `cmd[0x2E..=0x34]` wire contract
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

    /// packed `cmd[0x31]` IQ byte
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

    /// pack into `cmd[0x2E..=0x34]`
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
            u8::from(self.dr_fit),
            self.roll_bits(),
            self.dr_params,
        ])
    }

    /// unpack & validate `cmd[0x2E..=0x34]`
    pub fn from_ext_bytes(ext: &[u8; CMD20_EXT_LEN]) -> Result<Self, String> {
        let (c30, c31, c32, c33, c34) = (ext[2], ext[3], ext[4], ext[5], ext[6]);
        if c30 & 0xA0 != 0 || c32 > 1 || c33 & 0xC0 != 0 || c33 == 0x20 || c34 & 0x80 != 0 {
            return Err(format!("reserved wire bits non-zero: {ext:02x?}"));
        }
        let qword = u32::from(ext[0]) | (u32::from(ext[1]) << 8) | (u32::from(c30) << 16);
        let q19 = qword & 0x7_FFFF;
        let out = Self {
            quartz_fmt: (q19 & 7) as u8,
            quartz_year: ((q19 >> 3) & 0x7F) as u8,
            quartz_month: ((q19 >> 10) & 0x0F) as u8,
            quartz_day: ((q19 >> 14) & 0x1F) as u8,
            vignette: ((qword >> 19) & 3) as u8,
            lens_dist: ((qword >> 22) & 1) != 0,
            chroma_nr: c31 & 3,
            luma_nr: (c31 >> 2) & 3,
            sharpness: (c31 >> 4) & 3,
            dr_shift: (c31 >> 6) & 3,
            dr_fit: c32 != 0,
            dr_params: c34,
            roll_q: ((c33 << 2) as i8) >> 2,
        };
        out.validate()?;
        Ok(out)
    }
}

/// pack `Cmd20Ext` into `cmd[0x2E..0x35]`
pub fn pack_ext(ext: &Cmd20Ext, cmd: &mut [u8]) -> Result<(), String> {
    let tail = ext.to_ext_bytes()?;
    cmd[CMD20_EXT_OFF..CMD20_LEN].copy_from_slice(&tail);
    Ok(())
}

/// unpack & validate `cmd[0x2E..0x35]` from a `cmd 0x20` packet
pub fn unpack_ext(cmd: &[u8]) -> Result<Cmd20Ext, String> {
    let tail: &[u8; CMD20_EXT_LEN] = &cmd[CMD20_EXT_OFF..CMD20_LEN]
        .try_into()
        .expect("fixed CMD20_EXT_LEN slice");
    Cmd20Ext::from_ext_bytes(tail)
}

/// validate an M6M-produced `cmd 0x20` packet
pub fn validate_cmd20_wire(cmd: &[u8]) -> Result<Cmd20Ext, String> {
    if cmd[0x23] & 0x08 != 0 || (cmd[0x23] >> 4) > 10 || ((cmd[0x0C] >> 1) & 7) > 6 {
        return Err(format!("invalid cmd[0x0C]={:#04x} or cmd[0x23]={:#04x}", cmd[0x0C], cmd[0x23]));
    }
    unpack_ext(cmd)
}

/// exact M5 `ipc_unpack_ext` + `iq_ipc_ext` decoded state
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct M5DecodedCmd20 {
    pub slot_cm: u32,
    pub slot_p1d: u32,
    pub job_flag15: u8,
    pub quartz_word: u32,
    pub job_iq: u32,
}

impl M5DecodedCmd20 {
    /// exact `afn_key = (slot_p1d >> 24) & !2` consumed by `hooks/afn.fr80`
    pub const fn afn_key(&self) -> u32 {
        (self.slot_p1d >> 24) & 0xFD
    }

    /// decoded vignette mode `0..=3` consumed by `hooks/sgain.fr80`
    pub const fn vig_mode(&self) -> u32 {
        (self.slot_p1d >> 21) & 3
    }

    /// decoded `dr_shift` (`0..=2`) latched from `SCRATCH_JOB_IQ` by `hooks/iq.fr80`
    pub const fn dr_shift(&self) -> u32 {
        if (self.job_iq >> 16) != (IQ_MAGIC_HI >> 16) {
            return 0;
        }
        (self.job_iq >> 6) & 3
    }

    pub const fn dr_fit(&self) -> bool {
        (self.job_iq >> 16) == (IQ_MAGIC_HI >> 16) && (self.job_iq >> 8) & 1 != 0
    }

    pub const fn dr_params(&self) -> u32 {
        if (self.job_iq >> 16) != (IQ_MAGIC_HI >> 16) {
            return 0;
        }
        (self.job_iq >> 9) & 0x7F
    }
}

/// reference oracle matching M5 `hooks/exif.fr80:ipc_unpack_ext` + `hooks/iq.fr80:iq_ipc_ext` bit-for-bit
pub fn m5_expected_decode(cmd: &[u8; CMD20_LEN], prev_cm: u32, _prev_p1d: u32) -> M5DecodedCmd20 {
    let slot_cm = if cmd[5] >= 9 { u32::from(cmd[5]) } else { prev_cm };
    let qword = u32::from(cmd[0x2E]) | (u32::from(cmd[0x2F]) << 8) | (u32::from(cmd[0x30]) << 16);
    let slot_p1d = u32::from(cmd[6])
        | (u32::from((cmd[0x0C] >> 1) & 0x7F) << 8)
        | (u32::from(cmd[0x23] >> 4) << 15)
        | (u32::from((cmd[0x23] >> 1) & 3) << 19)
        | (((qword >> 19) & 3) << 21)
        | (((qword >> 22) & 1) << 24)
        | (u32::from(cmd[0x33]) << 26);

    M5DecodedCmd20 {
        slot_cm,
        slot_p1d,
        job_flag15: cmd[0x23] & 1,
        quartz_word: qword & 0x7_FFFF,
        job_iq: IQ_MAGIC_HI
            | u32::from(cmd[0x31])
            | (u32::from(cmd[0x32] & 1) << 8)
            | (u32::from(cmd[0x34] & 0x7F) << 9),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_unpack_roundtrip_and_m5_decode() {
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
            assert_eq!(unpack_ext(&cmd).expect("valid packet must unpack"), ext);

            let dec = m5_expected_decode(&cmd, 3, 1);
            let decoded_rq = (((dec.slot_p1d >> 26) as u8) << 2) as i8 >> 2;
            assert_eq!(decoded_rq, rq);
            assert_eq!(dec.vig_mode(), 3);
            assert_eq!(dec.dr_shift(), 2);
            assert_eq!(dec.dr_fit(), ext.dr_fit);
            assert_eq!(dec.dr_params(), u32::from(ext.dr_params));
            assert_eq!(dec.quartz_word, ext.quartz_word());
        }

        let off = Cmd20Ext { vignette: 1, lens_dist: false, ..Cmd20Ext::default() };
        let mut cmd = [0u8; CMD20_LEN];
        pack_ext(&off, &mut cmd).unwrap();
        assert_eq!(unpack_ext(&cmd).unwrap(), off);
        assert!(validate_cmd20_wire(&cmd).is_ok());
    }
}
