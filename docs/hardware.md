# Sigma Merrill (DP1M C77 / DP2M C78 / DP3M C79) hardware & firmware reference

Technical reference for the firmware builder & payloads. See [README.md](../README.md) for installation & configuration & [recovery.md](recovery.md) for boot recovery & emergency flashing. Address tables below show DP2M (`C78`, `DP2MV105.bin`) values; per-camera M6M specs for DP1M (`DP1MV104.bin`), DP2M (`DP2MV105.bin`), & DP3M (`DP3MV102.bin`) live in `crates/dp2m/src/m6m/model.rs`, while M5Slave (`Firm.bin`) addresses are identical across all three models

| Chip | Image | CPU | Role |
| --- | --- | --- | --- |
| M6M | `C77FRM.bin` / `C78FRM.bin` / `C79FRM.bin` | ARM946E-S, big endian | UI, settings, live view, capture control |
| M5Slave | `Firm.bin` | Fujitsu FR80 ("TRUE II"), big endian | capture ISP, JPEG & X3F pipeline |

## 1. Firmware package & updater

`DP2MV105.bin` (25,968,896 B; `DP1MV104.bin` & `DP3MV102.bin` share the same container layout w/ magic `SIGMA.CODP1M` / `SIGMA.CODP3M`):

| Offset | Length | Contents |
| --- | --- | --- |
| `0x00000000` | `0x80` | header: magic `SIGMA.CODP2M`, version strings at `0x10` / `0x30` / `0x40`, date `0x50`, LE u32 final-M6M offset `0x64`, stage flags `0x70` |
| `0x00000080` | `0x00820000` | bridge M6M image (kept stock) |
| `0x00820080` | `0x00884080` | M5Slave (`Firm.bin`, magic `SIGMA.CODSLRSD15`, `VA = file_off + 0x3BF80`) |
| `0x010A4100` | `0x00820000` | M6M (`C78FRM.bin`, magic `FUJITSU!`: `0x20000` IPL + `0x800000` S3 mapped at `0xA0000000`) |

- Stage flags `0x31`: the running firmware flashes the bridge (bit 0) & reboots; the bridge flashes the M5 (bit 5) & the final M6M (bit 4)
- The version at `0x10` is parsed as `major.minor` & must be at least 1.05. The update screen prints the new version from the header & "Current version" from immediates in the running M6M (`0xA005F87C`)
- dp2m writes `DP2MV<major><minor>.bin` (default `DP2MV200.bin`) & patches the "Current version" immediates & the debug banners (`0xA005FC3C`, `0xA005FC5C`, `0xA005FC7C`) in its own M6M
- `Firm.bin`, `C78FRM.bin` (& the stock name `C78_M6M5.bin`) in the card root are debug updates: no version check, the screen shows a banner & the file timestamp
- Error **`0002`**: `Firm.bin` has non-stock bytes at `VA >= 0x00800000` (outside the 8 MB NOR) or the checksum at `Firm.bin[0x4C..0x50]` does not equal `sum(Firm.bin[0x80..0x800080])`. If the screen locks, remove the battery; the camera boots its previous image

---

## 2. M5Slave (`Firm.bin` — Fujitsu FR80 Big-Endian, "TRUE II")

### 2.1 ISA & Silicon Pitfalls

- **Shift opcodes** (verified against GNU binutils `cpu/fr30.cpu` & stock ROM `0x4D3F6E..0x4D3F72`: `b1f1 lsr2 #31; a610 add; b810 asr #1`):
  - `0xB0` = `LSR #u4, Ri` (logical right shift)
  - `0xB4` = `LSL #u4, Ri` (logical left shift)
  - `0xB8` = `ASR #u4, Ri` (arithmetic right shift)
  - Swapping `0xB0`/`0xB8` corrupts signed negative Foveon CCMatrix off-diagonals & clamps signed grain/3D-LUT deltas
- **Sign/zero extensions**: `0x978r = extsb`, `0x979r = extub`, `0x97Ar = extsh`, `0x97Br = extuh`
- **Unsigned pointer compares**: `0xE4 = blo/bc` (borrow set, `dst < src` unsigned), `0xE5 = bhs/bnc` (`dst >= src` unsigned). Use `blo`/`bhs` for SDRAM pointer bounds rather than signed `blt`/`bge`
- **Indexed load hygiene**: Avoid `ldub @(r13, Rx), r13` (`dst == index`); `crates/dp2m-emu/src/fr80/asm.rs` rejects it at assembly time
- **D-Cache / on-chip Data RAM physical aliasing** (Fujitsu FR80 Hardware Manual `CM71-10147-2E` §§5.3.3, 5.4.5, 5.4.6): on FR80, the physical Data Cache SRAM array is the exact same SRAM mapped as CPU-only Data RAM at `0x00008000..0x0000BFFF` when `DCHCR @ 0x03E3 == 0x00`. Stock boot (`0x483064: stb #0, @0x03E3`) keeps `DCHCR = 0x00` permanently because REALOS stores its live kernel state there (`current_tcb @ 0x80C4`, ready/timer queues `0x80CC..0x81FF`, all 16 TCBs `0x8200..0x84BF`, semaphores `0x84C0..0x874F`, eventflags `0x8750..0x8ADF`, and `T02`/`T03`/`T16` stacks). Enabling `DCHCR.ENAB = 1` overwrites live REALOS kernel RAM on any SDRAM cache fill (`CARR @ 0x03E0 = 0x47` makes `0x80000000..0xBFFFFFFF` cacheable) and retains the clobbered bytes after disabling D-cache, crashing REALOS. **Never enable FR80 D-cache on M5Slave**; CPU SDRAM writes stay directly visible to DMA, and hot per-frame LUTs use verified dead/safe on-chip SRAM directly instead (`T01` exited boot stack `0x00008F40..0x000096BF`, idle NOR-flasher Work SRAM `0x6A010000..0x6A010487`, and ephemeral `stage[4]` `T06` Work SRAM `0x6A019D00..0x6A01C7FF`)

### 2.2 NOR Flash Constraints & Layout

- Physical NOR flash holds `VA < 0x00800000` (`file_off < 0x7C4080`). `s2[0x7C4080..]` must remain bit-exact stock
- **Stock M5 updater constraint (`0x0049580A`, `"Overwrite Normal Camfile"`)**: on physical cameras, the 1-step stock updater unconditionally preserves `VA 0x00100000..0x00480000` (Bank B) from the previous NOR image before flashing, so Bank B is **never** written in a stock update. All custom M5Slave code & tables live strictly in **Bank A** (`0x005D0000..0x00800000`), and `crates/dp2m/src/m5/mod.rs` enforces at build time that `VA 0x00100000..0x00480000` is bit-exact stock (`0 B` modified in Bank B)
- Checksum invariant: `u32_be(s2[0x4C..0x50]) == sum(s2[0x80..]) == sum(s2[0x80..0x800080])` (mod `2^32`)
- **Bank A**: `0x005D0000..0x00800000` (`2,293,760` B) — 100% of custom M5Slave code & tables (`1,684,544` B used, `609,216` B / `594 KiB` free). All `372` 1D tone LUTs use a lossless `512 B` run-length layout (`256 × u16` run counts for monotonic 8-bit outputs: `0 LSB` max error / `0.0000` RMS across all `1,523,712` entries, expanded on-the-fly into `SCRATCH_LUT1D_BUF` at `0x80110000` by `VA_STR_BLEND_LUT1D`)
- Bank A layout (`crates/dp2m/src/m5/mod.rs` & `firmware/m5/addrs.inc`):

| VA | Content |
| --- | --- |
| `0x005D0000..0x005D03C0` | hook stubs (table in 2.4) |
| `0x005D1500` | spatial driver (`firmware/m5/spatial.fr80`, `2,306` B) |
| `0x005D2000` / `0x005D2100` | halation LUT / grain envelopes |
| `0x005D2400` / `0x005D2800` / `0x005D2900` | per-mode meta (225 entries, modes `9..233`) / mono table / MCAS identity |
| `0x005D2B00` / `0x005D2B10` / `0x005D2C00` | SD LUT path template / FX level table (`VA_FX_LEVELS`, 8 B) / clamp LUT |
| `0x005D3000` | CMCM table (`9..198`) |
| `0x005D4900..0x005D49E0` | crop size, rect, & isotropic pyramid tables (`4` 3:2 sizes × `6` aspect ratios) |
| `0x005D49E0..0x005D5000` | crop hooks (`crop_lookup`, `crop_enc`, `crop_prev`, `exif_cs`) |
| `0x005D5000` / `0x005E7000` | MCAS sRGB / AdobeRGB (`19..150`) |
| `0x005F9000` / `0x00611000` | 190 lossless `512 B` run-length 1D LUTs sRGB / AdobeRGB (`9..198`) |
| `0x00629000` | 40 B&W toners (`151..190`) |
| `0x0062E000` / `0x006B4000` | 132 sRGB / 132 AdobeRGB 3D LUTs (`LUT3D_STRIDE = 0x1028`) |
| `0x0073A000..0x0073FE00` | paperless negative helpers (`firmware/m5/neg.fr80`, `1,530` B: `neg_meta`, 0-mul packed-16+16 SWAR `neg_inv`, Q8 C-41 orange-mask affine), 21 flat-neg CMCMs & lossless `512 B` sRGB/AdobeRGB 1D LUTs (`199..219`) |
| `0x0073FE00..0x00741C00` | Filter Strength `-1.0..+1.0` tables (`VA_STR_ALPHA_Q8`, `VA_STOCK_CMCM_Q10`, uncompressed `VA_ARGB_STD_LUT`) & `strength.fr80` (`1,846` B, incl. 32-bit word `str_sepia_scale`) |
| `0x0074AC00..0x0074AE00` | GR HDF highlight curve (`VA_HDF_OPT_LUT`, 256 B), HDF levels (`VA_HDF_LEVELS`, 4 B: `[0, 72, 148, 255]`), extended IPC unpack (`VA_IPC_UNPK_EXT`) |
| `0x0074AE00..0x0074C000` | unified isotropic scatter pyramid kernels (`firmware/m5/scatter.fr80`: `VA_SCATTER_BLUR121`, `VA_SCATTER_BLUR5SYM`, `VA_SCATTER_HDF_PYR`, `VA_SCATTER_BLUR_DUAL`) |
| `0x0074C000..0x00750E00` | Quartz Date Back imprinter (`firmware/m5/quartz.fr80` @ `VA_QUARTZ_IMPRINT`), 256×4 B amber phosphor ramp (`VA_QUARTZ_LUT` @ `0x0074C800`), 11×32×48 pre-bloomed 7-segment glyphs (`VA_QUARTZ_GLYPHS` @ `0x0074CC00`, `16,896` B) |
| `0x00750E00..0x00753000` | unified SWAR fast paths (`VA_GRAIN_FAST`: `r5=0` pure grain, `r5=1` 8×1 Q6/Q7 Halation & GR HDF, `r5=8` fused Halo+Grain & HDF+Grain; `0.00` NOR reads/pair) |
| `0x00753000..0x00755000` | YCC engine (`firmware/m5/ycc.fr80`, `7,392` B @ `VA_YCC_SUB`) |
| `0x00755000..0x00762800` | Sigma fp/BF + DuoTone tables (`220..232`: CMCM, MCAS sRGB/AdobeRGB, 3D LUTs sRGB/AdobeRGB, lossless `512 B` 1D LUTs sRGB/AdobeRGB incl. BF `Rich` & `Calm`, 8 DuoTone toners), plus packed `233` True Mono top-layer Foveon mono |
| `0x00762800..0x00762D00` | gain-aligned 1D LUT strength table (`VA_CMCM_INVG_Q10`), HW RAW `SpatialGain` vignette hooks (`VA_SGAIN_BUILD_HOOK`, `VA_SGAIN_MOD_HOOK`, `VA_VIG_COEFFS`: 4 × i16 Q10 radial coeffs `0..3`, positive corner lift capped to 3-channel headroom) |
| `0x00762D00..0x00764200` | HW `Im_AFN` radial & affine warp (`VA_AFN_HOOK` `hook_afn.fr80`, `VA_AFN_SIZES`, `VA_AFN_PROFILE` `"AFN2"` signed Q30 `k1/k2/k3/zoom/s_cb/s_cr` for Distortion & Auto-Horizon; FREE-mode MMIO `0x40160000`, clock-stop `0x5000000A`) |
| `0x00764200..0x0076B440` | HW IQ pipeline (`hooks/iq.fr80`: `iq_ipc_ext`, `iq_hn_stage`/`iq_hn_get0`/`iq_hn_get1` job latch + DR200/DR400 HN threshold shift leaving `Im_MBch` RAW WB pre-gain unhooked, real HW B2Y YNR Luma NR @ `0x40100700` via `iq_ynr_hook`, `Im_SPR` Chroma NR, B2Y Sharpness, `iq_contrast_hook`, per-channel RGB 1D LUTs + 0.00 s B&W/DuoTone HW toners, linear DR200/DR400 shoulder remap `VA_IQ_DR_IDX` @ `0x00764D00`), Auto-Horizon rotation LUT (`VA_AFN_ROT_LUT` @ `0x00764C00`), 20 B direct Q7 top-layer Foveon photodiode matrix (`VA_BTOP_Q7` @ `0x00768D00`: `[0x0200, 0, 0, 128, 0, 0, 128, 0, 0, 128]`), `hooks/matrix.fr80` body (`VA_MATRIX_BODY` @ `0x00768E00`, jumped from 8 B stub @ `0x005D0000`), DR100+/DR200+/DR400+ output-space shoulder generator `iq_dr_fit` (`VA_IQ_DR_FIT` @ `0x00769100`), & its knee / limit / shape tables (`VA_IQ_DR_TBL` @ `0x00769400`) + `4096 × u16` Q12 `log2` table (`VA_IQ_LOG2` @ `0x00769440`) |

### 2.3 On-Chip SRAM & SDRAM Map (Audited Across `Firm.bin` DP1M/DP2M/DP3M)

**FR80 On-Chip SRAM** (identical across DP1M/DP2M/DP3M; `DCHCR = 0x00` MUST remain disabled per FR80 §5.4.6):

| Range | Size | Latency | Usage & Safety Bounds |
| --- | --- | --- | --- |
| `0x00008F40..0x000096BF` | `1,920 B` | **1 cycle** (CPU-local SRAM) | Inside permanently exited boot task `T01` stack (`0x8F3C..0x96EB`). Holds hot LUTs & frame state: `SCRATCH_CLAMP_LUT` (`0x8F40`, 1,024 B), `SCRATCH_GRAIN_SCALE` (`0x9340`, 256 B), `SCRATCH_BLUR_LINE` (`0x9440`, 256 B), `SCRATCH_HDF_CB_1D` (`0x9540`, 84 B), `SCRATCH_HDF_CR_1D` (`0x9594`, 84 B), `SCRATCH_SF_CBCR_1D` (`0x94E4`, 324 B), `SCRATCH_FAST_FRAME` (`0x95F0..0x96BF`, 208 B `ycc.fr80` / `0x9618..0x96BF`, 168 B `fg_halo_grain` / `0x9638..0x96BF`, 136 B `scatter_fast`). Not DMA-accessible |
| `0x6A010000..0x6A0104D7` | `1,240 B` | ~2–4 cycles (Work SRAM) | Persistent idle NOR-flasher Work SRAM (safe outside firmware update; `0x6A0104D8..0x6A0107FF` IS used at runtime — do not touch). Hosts `SCRATCH_TONER_BUF` (`0x6A010000`, 512 B), `SCRATCH_SF_ROW_CACHE` (`0x6A010200`, 480 B active grid-row cache for `scatter_fast` / `ycc`), & `SCRATCH_C41_WORK` (`0x6A010400`, 136 B) |
| `0x6A019D00..0x6A01C7FF` | `11,008 B` | ~2–4 cycles (Work SRAM) | **Ephemeral `stage[4]`-only safe window** inside `T06` stack (`0x6A019C64..0x6A01C7FF`). Hardware IRQs & `INT #0x40` syscalls switch `CCR.S=0` to SDRAM `SSP` (`0x800F4C60`); strictly after `stage[2]` (`0x540E28`, worst-case `SP = 0x6A01A858`) & `MDF_W_close` return, `ycc.fr80` keeps `T06` `SP >= 0x6A01C974` (372 B margin) and stages split Sakamoto vertices (`SCRATCH_SAK_VERTS_SRAM` `0x6A019D00`, `17×9×9×4 = 5,508 B` Y:Cb words + `SCRATCH_SAK_CR_SRAM` `0x6A01B284`, `17×9×9×1 = 1,377 B` Cr bytes) plus the `512 × 8 B` (`4,096 B`) Work-SRAM Sakamoto cache (`SCRATCH_SAK_CACHE_SRAM` `0x6A01B800..0x6A01C7FF`, `0` SDRAM vertex/cache reads) here per shot. **Never** store cross-shot state above `0x6A01A857` |

**Main SDRAM** (uncached for CPU data reads/writes because `DCHCR = 0x00`):

| Range | Size | Usage & Notes |
| --- | --- | --- |
| `0x80000000..0x800F4C60` | ~979 KB | `.bss`, RTOS fixed pools (`0x8005AB50..0x800EDBE0`), system stack (`sp` init `0x800F4C60` @ `0x482B88`) |
| `0x800F5000..0x8050DFFF` | ~4.1 MB | Unused after boot (`0x801A0000` @ `0x48311C` is an offline factory RAM test) |
| `0x80100000..0x80113500` | `77.25 KiB` | **Custom SDRAM scratch**: halation grids (`0x80100000` `SCRATCH_HALO_GRID`, `0x80101100` `SCRATCH_HALO_CORE`), fill grid (`0x80102200`), SD LUT load buffer (`0x80103500..0x80104540`), SD read count (`0x80104540`), active crop mode (`0x80104544`, `SCRATCH_CROP_MODE`), active Filter Strength (`0x80104548`, `SCRATCH_STRENGTH`), packed 19-bit Quartz Date (`0x8010454C`, `SCRATCH_QUARTZ_DATE`), SD path (`0x80104550`), Sakamoto cached strength (`0x801047F4`, `SCRATCH_SAK_STR`), cache magic + cached `lut3d` VA (`0x801047F8`, `'SAK2'`), expanded split LUT vertices (`0x8010C800` `SCRATCH_SAK_VERTS` `5,508 B` Y:Cb + `0x8010DD84` `SCRATCH_SAK_CR` `1,377 B` Cr), scaled 1D LUT (`0x80110000..0x80111000`), blended matrix scratch (`0x80111200..0x80111220`), 80×53 GR HDF chroma grids (`0x80111300` `SCRATCH_HDF_CB`, `0x80112400` `SCRATCH_HDF_CR`, 4,352 B each) |
| `0x8050E000..0x80FB0580` | 10.63 MB | Hardware JPEG output buffer (`0x4D4DD6`) |
| `0x80FB0580..0x81046580` | 600 KB | `PREVIEW_Y` (`0x80FB0580`), `PREVIEW_CB` (`0x80FFB580`), `PREVIEW_CR` (`0x81020D80`) (`0x4D71CC`, `0x4E9758`) |
| `0x81046580..0x8105A580` | 80 KB | `THUMB_Y/CB/CR` (`0x4E9770..0x4E9780`) — **written concurrently by background EXIF/SD task `0x4E9714`** |
| `0x80120000..0x80176BC0` | `347 KiB` | `Im_AFN` cached FREE-mode descriptor ring (`SCRATCH_AFN_CACHE` `0x80120000` 64 B header + `SCRATCH_AFN_DESC` `0x80120040`, up to `5,550 × 64 B` descriptors; cached plane-relative and rebased in place per bank) |
| `0x8104B580+` | — | Main RAW / RGB / YCC pipeline buffers: stock bank[0] starts at **`0x8104B580`** (ROM `0x000C603C` -> SDRAM `0x8000603C`), bank[1] at **`0x85552D90`** (256 MB SDRAM) |

Concurrency & buffer constraints (from stock `Firm.bin` static analysis):
- **Never place scratch or cross-shot state in `0x81046580..0x8105A580`**: background EXIF task (`0x4E9714`) DMAs thumbnail pixels over `0x81046580..0x81050580` concurrently on back-to-back shots
- **Keep `0x4D3EC8` at stock `0.70f` (`0x3F333333`)**: `W * H * factor` JPEG byte-budget multiplier; at `4704×3136`, `0.70f` caps output at `9.85 MB` (`<= 0x80EE71EC`, `824 KB` below `PREVIEW_Y`). Raising it to `0.80f` (`11.80 MB`) overflows into `0x80FB0580` (`PREVIEW_Y`)
- **Keep `0x4D738E` (`call 0x004D3E82`) and `0x4D7398` (`call 0x004D7F9E`) untouched**: `spatial.fr80` hooks `0x4D7222` (`0x004DD55C`, `is_wide`) before stock async hardware resizer `0x4D7DE2` so `PREVIEW_Y`, EXIF/X3F thumbnails, and Quick Review inherit all spatial effects with zero DMA-vs-CPU race; `0x4D7F9E` waits on both resizer DMA channels (`ch=0` Y, `ch=1` Cb/Cr via `0x4A88CA`)

### 2.4 Stock Symbols & Hook Table

| Stock VA | Original / Role | Hook VA | Source |
| --- | --- | --- | --- |
| `0x004D3770`/`0x004D3782` | `0x0053C178`/`0x0053BEF0` (CCMatrix) | `0x005D0000` | `firmware/m5/hooks/matrix.fr80` |
| `0x004E6414` | `0x004950E0` (4096B LUT sel) | `0x005D0180` | `firmware/m5/hook_lutsel.fr80` |
| `0x004E6424` | `0x004B3546` (12-sector MCAS) | `0x005D0200` | `firmware/m5/hook_mcas.fr80` |
| `0x004DC8F6` | `0x00497674` (set CS) | `0x005D0300` | `firmware/m5/hook_ipc_exif.fr80` |
| `0x004D76E2` | `0x004D4FF4` (EXIF CS) | `0x005D0320` | `firmware/m5/hook_ipc_exif.fr80` |
| `0x004E2862` | `0x004DCC48` (IPC cmd 0x20) | `0x005D0340` | `firmware/m5/hook_ipc_exif.fr80` |
| `0x005147C4` | `0x00512E30` (JPEG EXIF CS & dim) | `0x005D4C80` | `firmware/m5/hook_ipc_exif.fr80` |
| `0x00514680` | inline 22 B (X3F EXIF CS) | inline | `crates/dp2m/src/m5/mod.rs` |
| `0x004D7222` | `0x004DD55C` (get job LDC) | `0x005D1500` | `firmware/m5/spatial.fr80` |
| `0x004D4120` | `0x004D8496` (HW JPEG run / crop) | `0x005D4A40` | `firmware/m5/hook_crop.fr80` |
| `0x004D73D2` | `0x004D38AA` (640×480 prev bars) | `0x005D4B40` | `firmware/m5/hook_crop.fr80` |
| `0x004E94BA` | `0x0053DDE4` (`SpatialGain_Build`) | `0x00762A00` | `firmware/m5/hook_sgain.fr80` (RAW vignette job hook & cache invalidation) |
| `0x00546D06` | `0x005307D6` (`SpatialGain_Fill`) | `0x00762B00` | `firmware/m5/hook_sgain.fr80` (14-bit circular RAW vignette) |
| `VA_SPATIAL` | called before grain/scatter | `0x00762D00` | `firmware/m5/hook_afn.fr80` (`Im_AFN` FREE-mode radial/horizon warp; Q38 `rn2`, source window `+2`, unsigned `blo/bhs` guards down to bank[0] `0x8104B580`) |
| `0x004D6EE0` | `0x005419BC` (HN stage) | `0x00764280` | `firmware/m5/hook_iq.fr80` (`iq_hn_stage`: latches `SCRATCH_IQ_ACTIVE` per job; `Im_MBch` left unhooked) |
| `0x00540A70`/`0x00540A90` | HN threshold getters | `0x007642C0`/`0x00764320` | `firmware/m5/hook_iq.fr80` (`iq_hn_get0`/`iq_hn_get1`: shifts HN alpha thresholds right by `dr_shift`) |
| `0x00497810` | `0x004B28C4` (`Im_B2Y_Ctrl_Ynr`) | `0x00764400` | `firmware/m5/hook_iq.fr80` (`iq_ynr_hook`: real HW B2Y YNR Luma NR @ `0x40100700`) |
| `0x004E5C42` | `0x00531CFC` (`Im_SPR_GetProfile`) | `0x00764500` | `firmware/m5/hook_iq.fr80` (`iq_spr_hook`: HW `Im_SPR` Chroma NR) |
| `0x004E60B2` | `0x00497F24` (B2Y sharpness tail) | `0x00764600` | `firmware/m5/hook_iq.fr80` (`iq_sharp_hook`: Off / Anti-Halo / Clarity) |
| `0x004DC884` | `0x004979A0` (`Contrast_Update`) | `0x00764800` | `firmware/m5/hook_iq.fr80` (`iq_contrast_hook`: per-channel 1D LUT dirty-latch; `iq_lut1d_commit` @ `0x00764860` / `iq_toner_lut1d` @ `0x00764980` invoked via `hook_mcas.fr80`) |

The two EXIF CS hooks at `0x005147C4` / `0x00514680` sit in SD15-era maker note writers (`0x513530..0x5145FA`, `0x514AD8`) w/ no static references; the M6M writes the file metadata (3.5)

Additional verified stock M5Slave addresses:
- `0x8000CC44`: live active Foveon Q7 signed 12-bit CCMatrix (9 × `u16 BE`, sign bit `0x0800`). Committed via `0x004B1F20(struct_ptr)` where `struct[0..2] = 0x0200`
- `0x80001B88`: live ColorSpace RAM flag (`1 = sRGB`, `2 = AdobeRGB`)
- `0x80012E46`: 18-byte SDRAM shadow of the live sRGB/AdobeRGB primary matrix (maintained by `0x4B20A6`). Copy from `0x80012E46` rather than MMIO `0x40100500` (byte-read hazard on MMIO)
- `0x0054CC94` / `0x00552C94`: stock 4096-byte Standard / Monochrome 1D tone LUTs (used to invert DP2M's native linear exposure scale)
- `0x00571368` (32 B `MCB`) / `0x0057139C` (20 B `MCID`): stock MCAS sector boundary & ID tables (`0x1AE`-byte MCAS struct committed via `0x004B2088(1, buf)`)
- `0x0048AB80` (`MDF_W_open`), `0x0048ABAA` (`MDF_W_close`), `0x0048ABD0` (`MDF_W_read`): native FAT32 SD I/O wrappers used to hot-load `D:\LUT1.BIN..D:\LUT8.BIN`
- `0x004DD702(job_id)` / `0x004DD72A(job_id)`: per-job `packed_cm` (`slot+0x150`) & `packed_1d` (`slot+0x14C`) getters. Stock modes `1..8` translate to native M5Slave enum (`3=Standard, 1=Sepia, 2=Mono`), so `ipc_unpack` only overrides `slot+0x150` when `cmd[5] >= 9`

### 2.5 Color Pipeline, RAW Bit Depth & `D2ML` SD-Card 3D LUT Format

- **Sensor / X3F RAW bit depth & M5 ISP stages**:
  - The Foveon F20 ADC & stored X3F TRUE-II (`SECi` fmt=30) data are **12-bit nonlinear** (real captures have `seeds=(512, 512, 512)` & a 13-entry Huffman table for diff bit-lengths `0..12`, ~42.35 MB for `4928×3264`)
  - M5's CAMF tables (`LinLUTsApplied = 1`, `LinLUTBitDepth = 14`, `LinLUTs_RR/GR/BR` `dims=[3, 1017]`, `u16` max `16383`) linearize the 12-bit sensor readings into a **14-bit linear** working space before `CCMatrix` (signed 12-bit Q7 at `0x8000CC44`) & the hardware 1D tone LUT (`4,096` entries = 12-bit index → 8-bit RGB, `0x0054CC94` Standard / `0x00552C94` Mono), followed by hardware 12-sector `MCAS` (Q10) & 8-bit `YCbCr 4:2:2`. `calibrate_lut_dp2m` (`crates/dp2m/src/pack.rs`) inverts stock `0x0054CC94` through the sRGB EOTF so film curves sample the hardware 12-bit LUT domain directly without depending on internal 14→12-bit scaling
  - **Native DNG feasibility (vs sd Quattro)**: on DP2M, M5 hardware-compresses the 3 Foveon layers directly into TRUE-II (`0x522040..0x5220C0`, `Raw-B/G/R Write Size`) & M6M's X3F saver (`0xA014210C..0xA0142540`) streams header + preview JPEG + CAMF + PROP + the 3 TRUE-II plane buffers (`job+0x1C/+0x20/+0x24`, sizes `job+0x48/+0x4C/+0x50`) straight to SD without uncompressed pixels ever reaching M6M. By contrast, sd Quattro (`SDQ_V113.BIN`) has TRUE-III hardware/DSP support for `Comp DNG RAW` / `DNG-S`. Even w/ playback disabled, decoding ~42 MB of TRUE-II on DP2M's ARM946 into ~96 MB of 16-bit LinearRaw + DNG tags is not practically viable without re-engineering M5's raw capture hardware path
- **Dual-colorspace 17×9×9 Q1 Sakamoto 3D residual LUT**: `17` luma (`step 16`) × `9` Cb (`step 32`) × `9` Cr (`step 32`) × `3` signed `i8` (`0.5`-LSB Q1 deltas) = `4,131` B (`LUT3D_STRIDE = 0x1028`). The driver expands the active LUT into split `4 B` Y:Cb words + `1 B` Cr bytes (`6,885 B`) on a ROM LUT change or each SD LUT load, staging them alongside the 512-entry Work-SRAM cache. It reads the residuals biased (`s8 ^ 0x80`, folding `-128 × 32` into the rounding term) to skip sign extension: the ROM copies are stored biased, & the driver biases a `D2ML` file in place after loading it
- **`D2ML` SD-card binary (`4,160` B = `0x1040`, Big-Endian)**:
  - `0x0000` (4 B): `"D2ML"` (`0x44324D4C`)
  - `0x0004` (1 B): version `0x01`
  - `0x0005` (1 B): `grain_amp` (`0..64`)
  - `0x0006` (1 B): `grain_profile` (`0=Neg, 1=Slide, 2=B&W`)
  - `0x0007` (1 B): `halo_gain` (`0..255`)
  - `0x0008` (1 B): `halo_tint` (`0=Crimson, 1=Neutral B&W, 2=Warm Amber`)
  - `0x0009` (7 B): ASCII tag (zero-padded)
  - `0x0010` (4,131 B): `17×9×9×3` Q1 `i8` residual LUT, zero-padded to `0x1040`
- **Stock 8.53 s capture pipeline clock & wait audit** (ROM-verified across DP1M/DP2M/DP3M):
  - **M5Slave clocks (`0x00482C58`, `0x50000004..0x5000000A`, `0x0488..0x048A = 0x0F`)**: already at 100% hardware-minimum dividers — **FR80 CPU `132.0 MHz`**, **Bus / Image / DSP / Periph `66.0 MHz`**, **SD `49.5 MHz`**, **ADC `18.86 MHz`**.
  - **Wait-state & RTOS delay audit**: `0` `dly_tsk` calls in M5 `T06` stages `0..4` (100% HW-IRQ driven by `B2Y`, `RAW_COMP`, `JPEG`, `RCH/XCH`); `0` bogus `OS_dly_tsk` calls in M6M capture, SLBus, FS, or SDIO (`DMA=ON`, `CO_SD_WAIT_POLL=1`). Dark frame (`StillCap_GetDFrameType @ 0xA003BAA2`) already skips dark exposure on normal daylight shots `< 45°C`. M6M SDIO UHS-I is enabled at boot (`gSD0_UHS_Enable=1`), while board clock setter `0xA011738A` caps SDR50 at `72 MHz` rather than `100 MHz`.
- **Physical DP2M stopwatch anchors & calibrated 132 MHz FR80 bus metrics** (`14.8 MP` JPEG L, shutter click → green LED off; FR80 D-cache is permanently OFF so wall time scales with `insns + 1×SRAM + 12×SDRAM + 24×NOR` cyc/pair at physical `132.0 MHz` + `8.53 s` stock base; dense worst-case on highlight-saturated `Ycc::synth`; run `cargo run --release -- bench` for the full report):

| Mode / Fast Path | Source | 14.8 MP L Time (vs 8.53 s stock) | Uncached SDRAM / pair | NOR / pair | Notes |
| --- | --- | --- | --- | --- | --- |
| Stock Standard (`fx=0`) | Physical DP2M | **8.53 s** (baseline) | 0.0 | 0.00 | pure HW B2Y + HW JPEG + ~42.35 MB X3F write |
| Vision 500T HW (`fx=0`) | Physical DP2M | **8.67 s** (`+0.14 s`) | 0.0 | 0.00 | HW CCMatrix + 1D LUT + 12-sector MCAS only |
| B&W Silver Toner / DuoTone `#1 +5` (no SW FX) | Emulator (132 MHz) | Est. `8.53 s` (`+0.00 s`) | **0.0** | **0.00** | pure HW per-channel RGB 1D LUT bypass (`VA_IQ_TONER_LUT1D`) |
| Stock Sepia + Eff +5 / Raw Negative (B&W) | Emulator (132 MHz) | Est. `10.09 s` (`+1.56 s`) / `10.46 s` (`+1.93 s`) | **1.0** / **1.5** | **0.02** / **0.00** | `13.5` / `14.5` insns/pair; 32-bit word `str_sepia_scale` & 8px word B&W `neg_inv` |
| DuoTone `#1 +5` + Grain | Emulator (132 MHz) | Est. `10.74 s` (`+2.21 s`) | **1.1** | **0.00** | `25.6` insns/pair; tone baked into HW RGB LUT, SW runs pure grain only |
| Pure Grain (`VA_GRAIN_FAST`, 8×2 SWAR) | Emulator (132 MHz) | Est. `12.16 s` (`+3.63 s`) | **2.0** | **0.00** | `39.2` insns/pair (pre-SWAR physical: `18.88 s`); hot LUTs in 1-cycle CPU SRAM |
| Halation Auto (`VA_GRAIN_FAST` `r5=1`, 8×1 Q6/Q7 SWAR) | Physical DP2M / Emu | **11.00 s** (`+2.47 s` sparse; dense est. `+5.65 s`) | **1.8** | **0.00** | `73.8` insns/pair; 80×53 isotropic pyramid + Work-SRAM row cache (`Y 16×16` seam `1.032×`) |
| GR HDF 1/4 / Halation + GR HDF 1/4 (`VA_GRAIN_FAST` `r5=1`) | Emulator (132 MHz) | Est. `14.71 s` (`+6.18 s`) / `14.71 s` (`+6.18 s`) | **1.8** / **1.8** | **0.00** | `83.0` / `82.6` insns/pair; 8×1 Q7/Q1 SWAR (`0 LSB` neutral chroma drift) |
| Raw Negative (C-41) | Emulator (132 MHz) | Est. `14.78 s` (`+6.25 s`) | **2.0** | **0.02** | `74.4` insns/pair; 0-mul packed-16+16 SWAR `neg_inv` + CPU SRAM `SCRATCH_CLAMP_LUT` |
| Film + Halo + Grain (`fx=6`) / GR HDF 1/4 + Grain | Emulator (132 MHz) | Est. `17.18 s` (`+8.65 s`) / `18.37 s` (`+9.84 s`) | **2.1** / **2.2** | **0.00** | `113.5` / `134.1` insns/pair; fused single-pass `VA_GRAIN_FAST` SWAR |
| 3D Spectral Slow (`fx=1`) / 3D + Halo + Grain (`fx=7`) | Emulator (132 MHz) | Est. `18.17 s` (`+9.64 s`) / `23.48 s` (`+14.95 s`) | **2.1** / **2.6** | **0.00** | `129.0` / `205.2` insns/pair; Work-SRAM split vertices (`0x6A019D00`) & 512-entry cache (`0x6A01B800`) |

---

## 3. M6M (`C78FRM.bin`, ARM946E-S big endian)

### 3.1 Memory map

S3 runs from SDRAM at `0xA0000000` (256 MB SDRAM), so code & tables in the image are writable at runtime

| Range | Use |
| --- | --- |
| `0xA0000000..0xA0800000` | S3 image |
| `0xA07FBC1C..0xA0A1F398` | zero-init RAM (scatter table `0xA07AD3CC`); image bytes from `0xA07FBC1C` are the exception vector source & are cleared at boot |
| `0xA0939684..0xA0939ACF` | NVRAM settings block (3.4) |
| `0xA0A1F398..0xA1B1F398` | heap |
| `0xA1B1F3A0..0xA1B5717C` | µITRON task stacks |
| `0xA1B57180..0xA2130000` | no references; payload `.bss` starts at `0xA1C00000` (guarded `< 0xA1CC0000`), `D2AP` standalone applet arena at `0xA1CC0000..0xA1E00000` (1.25 MB) |
| `0xA2130000..` | OSD: 8 bpp index plane `0xA2130000` (icons, text), RGBA4444 overlay `0xA21D8C00` (`R:12..15, G:8..11, B:4..7, A:0..3`, 640×480); LV & capture buffers |

**CP15 MPU, TCM & 2D DMA cache coherence** (byte-identical across DP1M `0xA0172320`, DP2M `0xA01720F0`, DP3M `0xA01726B0`):
- **16 KB ITCM (`0x00000000..0x00003FFF`) & 16 KB DTCM (`0x00004000..0x00007FFF`)**: both enabled at boot (`c1,c0,0 |= 0x00050000`). The scatter table (`0xA07AD3CC`) copies only `0x338` (824 B: exception vectors, IRQ trampoline, SWI cache helpers) from `0xA07FBC1C` into ITCM, leaving **`0x00000338..0x00003FFF` = `15,560 B` (`15.20 KiB`) 100% free**, zero-wait-state, and already executable under Region 1 (`Data AP=5, Instr AP=5`; single-port rule: put code only in ITCM, keep literal pools & LUTs in D-cached SDRAM). **DTCM is NOT free**: it holds active ARM mode stacks (`SVC 0x4200`, `IRQ 0x4600`, `FIQ 0x4640`, `SYS 0x8000`)
- **Region 1 (`0x00000000`, `16 KB` ITCM)**: covers ITCM (`0x00000000..0x00003FFF`, `I=0, D=0, B=0`, `Data AP=5, Instr AP=5`)
- **Region 2 (`0xA0000000..0xAFFFFFFF`, `256 MB`)**: stock sets `I-cache = 0` (`c2_i = 0x8`) & instruction AP = 0 (`c5_i` R2 = 0). `firmware/m6m/hooks.S` patches `0xA0172170` (`E3A00008 -> E3A0000C`) & `0xA0172190` (`E3800000 -> E3800C06`) at boot so Region 2 enables I-cache (`c2_i = 0xC`) & Priv/User read-execute (`c5_i` R2 = `6`), allowing SD-loaded `D2AP` applets (`DOOM.BIN`) to execute cached code from `0xA1CC0000..0xA1E00000` after `SWI 10` (`hw_dcache_sync`) + `SWI 15` (`hw_icache_inv_all`, ITCM `0x00000310`). `D-cache = 1` (`c2_d = 0xC`) & `Write-Buffer = 1` (`c3 = 0xC`, Write-Back No-Write-Allocate) remain stock
- **Region 3 (`0xA0000000..0xA07FFFFF`, `8 MB`)**: `I-cache = 1`, `D-cache = 1`, `Write-Buffer = 1`. Shadows Region 2 for S3 firmware & payload text
- **`SWI 9` (`hw_dcache_clean`, ITCM `0x0000020C` / S3 `0xA07FBE28`)**: cleans all `4 ways × 128 sets × 32 B = 16 KB` of L1 D-cache by index and drains the write buffer **without** invalidating clean cache lines. Used by `hud.c` before display/DMA reads to avoid `SWI 10`'s whole-D-cache invalidation penalty
- **`SWI 10` (`hw_dcache_sync`, ITCM `0x00000248` / S3 `0xA07FBE64`)**: dispatcher (`0x00000170`, S3 `0xA07FBD8C`) saves `{r0, r1}`, reads the SWI number from `[lr, #-2]` when `SPSR.T` is set (Thumb `svc #10`, used by 11 stock call sites e.g. `0xA0117504`), & jumps to `0x00000248`. That handler saves `r2`, cleans all `16 KB` of L1 D-cache by index (`mcr p15, 0, r2, c7, c10, 2`), restores `r2`, drains the write buffer (`mcr p15, 0, r1, c7, c10, 4`), invalidates the whole D-cache (`mcr p15, 0, r0, c7, c6, 0`), restores `{r0, r1}`, & returns (`movs pc, lr`); the I-cache is untouched & caller registers are preserved (`hw_dcache_sync()` in `firmware/m6m/dp2m.h` declares `lr`/`memory` clobbers). Call `hw_dcache_sync()` before & after DMA writes that overwrite SDRAM (`stock_fill_rect`, `stock_blit_bp4`, `stock_argb_commit`)
- **`SWI 11`/`12`/`13` range D-cache helpers (`hw_dcache_inv_range` ITCM `0x0000028C` / S3 `0xA07FBEA8`, `hw_dcache_clean_range` ITCM `0x000002B0` / S3 `0xA07FBECC`, `hw_dcache_clean_inv_range` ITCM `0x000002D8` / S3 `0xA07FBEF4`)**: operate on 32-byte D-cache lines by MVA (`SWI 11` invalidate, `SWI 12` clean + drain WB, `SWI 13` clean + invalidate + drain WB), restore `{r0, r1}`, & leave unrelated lines untouched. All three stock ITCM loops apply `ceil(r1 / 32)` body-before-test iterations (hanging on `r1 = 0`) while CP15 ignores `r0[4:0]`, so every wrapper aligns `r0` down to 32 B, adds `(p & 31)` to `r1`, & guards `n = 0`. Used by `labels.c` (tile publish via `SWI 12`), `hud.c` (`clean_argb_box` via `SWI 12` when `< 384` lines, small `clear_dma` rects via `SWI 13`), & `ui.c` (`sync_exif_dims` JPEG header scan via `SWI 13`)
- **`svc #5` privileged idle WFI (`m6m_idle_wfi` in `firmware/m6m/hooks.S`)**: hooked in ARM mode via `HOOK_ARM_CALL` (DP1M `0xA0172B4C`, DP2M `0xA017291C`, DP3M `0xA0172EDC`) over the stock no-op `bx lr` stub (`M_IDLE_WFI_OLD`); the SVC caller wraps the `bl` in `stmfd sp!, {r0, lr}` / `ldmfd sp!, {r0, pc}^`, & `m6m_idle_wfi` drains the write buffer (`mcr p15, 0, r0, c7, c10, 4`) then gates ARM946E-S GCLK (`mcr p15, 0, r0, c7, c0, 4`) until an IRQ arrives

### 3.2 Protected regions

The builder checks these against the stock image after patching:

| Range | Reason |
| --- | --- |
| IPL, `C78FRM.bin[0..0x20000]` | boot loader |
| `0xA0179000..0xA023D35A` | **Xilinx Spartan-6 XC6SLX25** FPGA bitstream (`803,674 B`, length at `0xA07AE444`, sync `AA 99 55 66` at `0xA0179010`, `IDCODE = 0x04004093`, `COR1 = 0x3D00` hardware CRC); streamed into volatile FPGA SRAM over `20 MHz` CSI/SelectMAP (`0xA0015818`, `FPGA.c` @ `0xA0178E7C`) on every boot. Drives Foveon F20 sensor timing, 3-layer AFE/TG calibration, dark-frame accumulation, & raw readout (`0xAF64D7C0..0xAF6507C0`) |
| `0xA07FBC1C..0xA0800000` | vector source, cleared at boot |
| word `0xA004D3D0` (`0xA07EEFCC`) | literal shared w/ other code; hook `Get_Menu_Table` instead |
| `0xA005D924..0xA005F1A0` | live screen code (ids 50..55) |
| `0xA07DEBF0..0xA07DEC0B` | their vtable slots |

Never write NVRAM `0xA0939774..0xA0939783`: language is at `0xA0939776` & LCD settings at `0xA0939778`

### 3.3 Payload & hooks

The M6M payload is C & assembly in `firmware/m6m/`, compiled w/ `clang --target=armeb-none-eabi -mcpu=arm946e-s -mthumb` (`-Oz` on M6M C units, w/ dedicated ARMv5TE `.S` files for 32-byte burst & DSP/SWAR hot loops) & linked w/ `ld.lld --gc-sections` into dead regions of the stock image:

| Region | Range | Size | Sections | Origin |
| --- | --- | --- | --- | --- |
| `CODE` | `0xA0059D50..0xA005D924` | 15,316 B | `.text` | factory screens 33..49 |
| `DATA` | `0xA0265670..0xA0268870` | 12,800 B | `.rodata`, `.data`, `.itcm` LMA, `.data_text*` boot-only code (`menus_unpack`, `nv_load_copy`) | f64 table used only by orphaned code |
| `LOOKS` | `0xA0094658..0xA009688C` | 8,756 B | `.lv` (data only) | orphaned Im_TFR driver |
| `LOOKS2` | `0xA0085B38..0xA0086F00` | 5,064 B | `.lv2`, `hud/expcomp/exif/labels` `.rodata` (data only) | orphaned Milbeaut `Im_VLD` / `Im_DISP` driver |
| `HIF` | `0xA0087F7C..0xA008AB90` | 11,284 B | `.hif_rodata*` (data only) | dead HDMI `Im_HIF` (`DP1M 0xA0088190`, `DP3M 0xA0088498`) |
| `MBCH1` | `0xA008E4F0..0xA008FE60` | 6,512 B | `.mbch1_rodata*`, `lutfit/lutimp/cmfav` `.rodata` (data only) | dead `Im_MBch` table cave (`DP1M 0xA008E704`, `DP3M 0xA008EA0C`) |
| `MBCH2A` | `0xA0091B9C..0xA0092008` | 1,132 B | `.mbch2a_rodata*` (data only) | second `Im_MBch` table cave (`DP1M 0xA0091DB0`, `DP3M 0xA00920B8`) |
| `MBCH2B` | `0xA0092038..0xA0092AC4` | 2,700 B | `.mbch2b_rodata*` (data only) | `applet`/`custom`/`tools`/`exif`/`labels`/`lv` rodata (`DP1M 0xA009224C`, `DP3M 0xA0092554`) |
| `REC1` | `0xA00AC868..0xA00AD83C` | 4,052 B | `.rec1_rodata*` (data only) | `hud`/`arm/hud`/`catalog` rodata (`DP1M 0xA00ACA7C`, `DP3M 0xA00ACD84`) |
| `MENU` | `0xA07EC9CC..0xA07EDC0C` | 4,672 B | `.menu` (incl. `dp2m_zh_pool`) | factory service menus 0x18..0x22 |
| `APPLET` | `0xA002A834..0xA002B5E0` | 3,500 B | `.applet` | zero-xref orphaned S3 code |
| `LVCODE` | `0xA0140CB0..0xA01415B0` | 2,304 B | `.lv_text` | zero-xref orphaned S3 code |
| `MCAS` | `0xA0109240..0xA010E038` | 19,960 B | `.lv_mcas` (`lv/hud/arm/hud/qs/lutfit/lutimp/cmfav`), `.cqs_text` | uncalled `fj_gpio_*_ex` / HAL fns |
| `QSMENU` | `0xA07EFD8C..0xA07F0C8C` | 3,840 B | `.qsmenu` (data only) | superseded stock QS slot tables 0xE5..0xEC |
| `FOCUS` | `0xA0107BD8..0xA0108E14` | 4,668 B | `focus.o`, `dp2m_string_off`, `.focus.text*`, `.focus.rodata*`, `.focus.menu*` | orphaned `CODE_107` zero-xref `fj_gpio` HAL fns |
| `EOS` | `0xA005DADC..0xA005E344` | 2,152 B | `.eos` (`nvram.c` helpers, `expcomp.c`) | unused screen 51 (`0x33`) factory code |
| `X3F` | `0xA002D504..0xA0030024` | 11,040 B | `.x3f_text`, `.x3f_rodata`, `.x3f.menu` (`ptp.c`, `eos.c`, `0x9505`/`0x9506`, `Screen 0x25..0x29`, silent shutter) | dead stock X3F/service block (`DP1M 0xA002D738`, `DP3M 0xA002D9F4`) |
| `ITCM` | `0x00000400..0x00004000` | 15,360 B | `.itcm_text` (code only, loaded via boot copy) | free zero-wait-state ARM946E-S ITCM above vectors/SWI |
| `RAM` | `0xA1C00000..0xA1E00000` | 2 MB | `.bss` (incl. the decoded menu tables `m_*`), zeroed in 16 B bursts by `dp2m_itcm_boot` | unreferenced SDRAM |

- `REGIONS` in `crates/dp2m/src/m6m/model.rs` generates the linker `MEMORY` block (`out/m6m/regions.ld`); `firmware/m6m/m6m.ld` maps sections to regions across 17 S3 caves (`119,752 B` total) + `15,360 B` ITCM (`dp2m audit` enforces exact per-region budgets, `0` linker veneers, `0` forbidden ARMv6+ opcodes, `0` `$d` literal pools/data objects inside ITCM, 8-byte SP alignment across every `.dp2m.hooks` code target, and a strict `<= 256 B` call-chain stack depth ceiling). The builder & `dp2m audit` reject any `SHF_ALLOC` section outside declared caves & reject executable (`SHF_EXECINSTR`) sections inside `0xA0070000..0xA00B8000` (`LOOKS`, `LOOKS2`, & `HIF` overlap `Camera`'s HLE driver stub range)
- Screen vtable slots: `0x21` (`0xA07DEBAC`) hosts `SCREEN_DOOM` (`doom_screen`) when `:doom` is enabled; `0x22` `SCREEN_FOCUSING` (`focus_screen`); `0x23` `SCREEN_LV_OVERLAYS` (`overlay_screen`, "Grid Segment Display"); `0x24` `SCREEN_LV_SETTINGS` (`lv_settings_screen`, "Live View"); `0x25` `SCREEN_LENS_SHUTTER` (`lens_shutter_screen`, "Lens & Shutter"); `0x26` `SCREEN_IQ_PIPE` (`iq_screen`, "Image Processing"); `0x27` `SCREEN_FBRK` (`fbrk_screen`, "Focus Bracketing"); `0x28` `SCREEN_AEL_CUSTOM` (`ael_custom_screen`, "AEL Custom"); `0x29` `SCREEN_CM_FILTER` (`cm_filter_screen`, "Color Mode"); `0x2A` `SCREEN_LUT_IMPORT` (`lutimp_screen`, "Import .cube LUT"); `0x2B` `SCREEN_DISP_POWER` (`disp_power_screen`, "Display & Power"); unused slots (`44..49`) are set to `dp2m_ret0`, after checking that each still points into `CODE`
- Stock functions are absolute symbols in `firmware/m6m/stock.S` w/ bit 0 set for Thumb, so lld picks BL or BLX
- `crates/dp2m/src/m6m/codegen.rs` generates `catalog.c` / `catalog.h`: strings, menu tables, the film table & the live-view looks
- Menu tables ship packed (`pack_menu` in `codegen.rs`; DP1M: 4,046 B of records + 468 B `dp2m_menu_fn` + 616 B `dp2m_menu_packs` index vs 18,176 B of 32-byte rows). Each `mp_*` record stays in its menu's cave; the format is documented above `menus_unpack` in `ui/ui.c`. `menus_unpack` (in `DATA`) decodes every record into its RAM table `m_*` (+ zero row) at the start of `nv_load_copy` & again in `labels_boot`, since `.bss` can come back decayed after a short power cycle. `dp2m_menus`, the ISO `HOOK_WORD` pool words, `m_9` & `m_qs_slot_tmpl` point at the RAM tables. `catalog.c` keeps the readable rows as comments & `verify` checks the decoded tables against them row by row (`Build::mach` decodes before each check)

Every patch to stock code is a 16-byte record `{kind, site, target, expect}` (BE) in the non-allocated section `.dp2m.hooks`, written w/ the `HOOK_*` macros (`firmware/m6m/dp2m.h`) or the `hook` assembler macro (`firmware/m6m/hooks.S`). The builder checks `expect` against the stock bytes, fails on a mismatch, then applies:

| Kind | Effect | `expect` |
| --- | --- | --- |
| `HOOK_CALL` (1) | retarget the Thumb BL/BLX at `site` to `target` | original callee |
| `HOOK_BL` (2) | write a Thumb BL to `target` over 4 bytes | stock bytes |
| `HOOK_WORD` (3) | write a 32-bit value | stock word |
| `HOOK_HALF` (4) | write a 16-bit value | stock halfword |
| `HOOK_ARM_CALL` (5) | retarget ARM 32-bit `BL` (`0xEBxxxxxx`) at 4B-aligned `site` to ARM `target` | original ARM callee |

Thumb BL reaches ±4 MB. Sources under `firmware/m6m/`: `ui/{ui,qs,submenu,cmfav,labels}.c` (settings, IPC, QS, submenus, integrated Color Mode screen, runtime label icons), `lv/{lv,hud}.c` + `arm/{hud,labels}.S` (LV color, composable overlays, ARMv5TE DSP/SWAR kernels), `capture/{shutter,longexp,expcomp,focus,tools,exif}.c` (electronic shutter, native-dial long exposure & Cached DFS, `±5.0 EV`, focusing, interval/bracketing/highlight-protect, JPEG EXIF), `lut/{lutfit,lutimp}.c` (on-camera `.cube` -> D2ML solver & SD importer), `sys/{nvram,custom,applet}.c` (NVRAM sanitization, `D2M2` + CRC-32 NOR record, D2AP v1 SD applet loader), `usb/{ptp,eos}.c` (PTP & Canon EOS transport), `hooks.S` (register-exact trampolines & Region 2 MPU patches), & `rt.S` (ARM946E-S burst `memcpy`/`memset`, `clz` `__aeabi_uidivmod`). Standalone `DOOM.BIN` lives in `firmware/doom/` & links outside `C78FRM.bin` via `dp2m build-doom`

### 3.4 NVRAM

Block `0xA0939684`: `0x44C` B in RAM, initialised from ROM defaults `0xA07F9E68`. The first `0x3C4` B persist to NOR bank 0 at offset `0x20` (flush `0xA004017A`, copy `0xA01674FA`, write `0xA00206FA`). Only `+0x04..+0x13` (`0xA0939688..0xA0939697`) is reserved (zero defaults, no stock accessor); `+0x14..+0x16` are stock display levels

| Address | Offset | Setting | Values (`firmware/m6m/lv/hud.c`, `ui/ui.c`) |
| --- | --- | --- | --- |
| `0xA0939688` | `+0x04` | color print paper | 0 = film's Auto paper, 1..8, 9 = Flat Scan (paperless positive), 10 = Raw Negative (C-41 orange-mask negative) |
| `0xA0939689` | `+0x05` | 3D spectral engine | 0 HW (Fast), 1 3D Spectral (Slow) (fx bit 0) |
| `0xA093968A` | `+0x06` | X3 fill | 0 Off, 1 +0.5, 2 +1.0, 3 -0.5 |
| `0xA093968B` | `+0x07` | Slowest Shutter Limit | 0..6 |
| `0xA093968C` | `+0x08` | focus peaking color / focus / center mark (`NV_PEAKCOL`) | `bits[1:0]` = Focus Peaking Color (0 Red, 1 Yellow, 2 White, 3 Black), `bits[3:2]` = Focus Ring Control (0 Standard, 1 Linear Fast, 2 Linear Medium, 3 Linear Fine), `bits[5:4]` = Focus Peaking Mode (0 Always, 1 MF Only, 2 Zoom Only), `bits[7:6]` = Center Mark (0 Off, 1 Dot, 2 Cross) |
| `0xA093968D` | `+0x09` | grain | 0 Off, 1 Auto (per-stock), 2 Low, 3 Medium, 4 High (fx bit 1 + `grain_lvl`) |
| `0xA093968E` | `+0x0A` | halation | 0 Off, 1 Auto (per-stock), 2 Low, 3 Medium, 4 High (fx bit 2 + `halo_lvl`) |
| `0xA093968F` | `+0x0B` | B&W darkroom paper | 0 = Auto, 1..8, 9 = Flat Scan (neutral paperless B&W), 10 = Raw Negative (inverted B&W silver negative) |
| `0xA0939690` | `+0x0C` | SD LUT slot | 0 = Auto, 1..8 |
| `0xA0939691` | `+0x0D` | focus peaking level / focus / LCD wake (`NV_PEAKSENS`) | `bits[1:0]` = Focus Peaking Level (0 Medium: HW `15` / SW `44`, 1 High: HW `10` / SW `24`, 2 Low: HW `22` / SW `72`, 3 Auto; HW & SW scale w/ `:peaking-threshold`), `bits[4:2]` = Auto Magnification (0 Off, 1 `1 sec.`, 2 `2 sec.`, 3 `5 sec.`, 4 `Hold`), `bit[5]` = AF-S Priority (0 Release, 1 Focus), `bit[6]` = LCD Wake Delay (0 `3 sec.`, 1 `0 sec.`) |
| `0xA0939692` | `+0x0E` | zebra / outer frame / USB mode (`NV_ZEBRALVL`) | `bits[2:0]` = Zebra Pattern Level (0 `95% IRE` `242`, 1 `90% IRE` `230`, 2 `100% IRE` `252`, 3 `Dual`, 4 `70% IRE` `164..195`), `bits[4:3]` = Zebra Pattern Color (0 Orange, 1 Red, 2 Yellow, 3 White), `bit[5]` = Outer Frame (0 Semi-transparent, 1 Black), `bits[7:6]` = USB Mode (raw 0 = EOS default, 1 = PTP, 2 = MSC) |
| `0xA0939693` | `+0x0F` | saved photo crop | 0 Full Frame (default), 1 Match LV Mask (crops saved JPEG & mattes preview to active LV aspect mask) |
| `0xA0939694` | `+0x10` | color mode effect | 0 = `0` (1.0x), `1..5` = `+1..+5` (`1.1x..1.5x`), `6..10` = `-1..-5` (`0.85x..0.25x`) |
| `0xA0939695` | `+0x11` | DuoTone palette | 0 = Auto (`#1 Navy/Orange`), `1..8` = curated fp DuoTone palettes (`#1..#6, #8, #9`) |
| `0xA0939696` | `+0x12` | EXIF / lens / shutter flags (`NV_EXIF_META`) | `bit[0]` = Extended EXIF (0 On, 1 Off), `bit[1]` = Long Exposure NR Off (0 Auto/Cached, 1 Off; synced to factory `+0x40B`), `bit[2]` = Distortion Correction (0 Off, 1 On), `bit[3]` = Shutter Mode (0 Mechanical, 1 Electronic; `fx` slot 11) |
| `0xA0939697` | `+0x13` | extra FX (`NV_EXTRA_FX`) | `bits[1:0]` = Highlight Diffusion `0..3`, `bits[4:2]` = Quartz Date `0..4`, `bits[6:5]` = Vignette Comp. `0..3`, `bit[7]` = Cached Long-Exposure DFS when `+0x12 bit[1]==0` (`fx` slot 12) |

Screen 61 (`0x3D`, Auto ISO Settings) is patched to 3 rows (Lower limit, Upper limit, Slowest Shutter Limit). Boot-time `nv_load_copy` (`qs_sanitize_nv`) sanitizes out-of-range / `0xFF` first-boot bytes in `+0x04..+0x13` back to `0`. Custom slots `C1..C3` / `F1..F2` persist 13 custom-FX bytes + 1 packed Focus Settings byte (`NV_PEAKCOL[5:2]` in low nibble, `NV_PEAKSENS[5:2]` in high nibble; stock `AF Limit Mode` lives inside `NV_CUR`) + 2 per-slot IQ bytes in `cs.fx` while leaving global Live View & Setup bits untouched

Stock fields used: exposure mode `0xA09396AC` (`+0x28`; 0..3 M/S/A/P, 4 Movie, 5..7 C1..C3, 8 playback, 9/10 F1/F2), shooting settings `0xA09396C0` (`+0x3C`, `0x8C` B, incl. `AF Limit Mode` `+0x85` & custom bounds `+0x96..+0x99`), color mode `0xA09396C3`, C1..C3 slots `0xA0939818`, backup `0xA09399BC`

The 2 KB NOR bank 0 record uses `0x00..0x3E3` for stock NVRAM; `0x3E4..0x7FF` has no stock accessor. Custom persistent state lives in payload `.bss` (`cs`, `0x1C4` B) headed by magic `"D2M2"` & terminated by an IEEE CRC-32 over `0x000..0x1BF`, and persists at **`0x400..0x5C3`** through `nv_flush_write` / `nv_load_copy` (`firmware/m6m/sys/custom.c`):

| NOR Offset | Size | Content |
| --- | --- | --- |
| `0x400..0x403` | `4 B` | head magic `"D2M2"` (`0x44324D32`) |
| `0x404..0x51B` | `0x118 B` | `F1`/`F2` shooting settings (`2 × 0x8C` B) |
| `0x51C..0x57B` | `0x60 B` | `5 × 16 B` per-custom-slot FX + `16 B` `fx_bak` (13 FX bytes, packed Focusing byte, per-slot `iq[2]`) |
| `0x57C..0x58B` | `0x10 B` | `8 × u16` extended Quick Set menu IDs (`QS3` `0..3` & `QS4` `4..7`) |
| `0x58C..0x58F` | `4 B` | active `iq_cur[2]` + global `prefs` (`night_lv`, focus bracketing, Pocket Lock, X3F Compat `[10]` (default `On`), QS Caption `[12:11]` `0..3` (`Auto`/`Below Cross`/`Lower Left`/`Upper Left`)); `iq_cur[0][5:0]` is the per-slot shooting IQ returned by `iq_pipe_word` |
| `0x590..0x593` | `4 B` | `u16 ael_tap` (default `MENU_SHUTTER_TYPE`) + `u16 ael_hold` (default `0x0001` ISO) |
| `0x594..0x59B` | `8 B` | Color Modes visibility mask `lo`/`hi` |
| `0x59C..0x5BB` | `0x20 B` | up to `32` ordered favorite Color Mode IDs (`0`-terminated; pinned at top of Color Mode menu & QS strip) |
| `0x5BC..0x5BF` | `4 B` | orthogonal Live View overlay bitfield `ov` (`[2:0]` aspect 0..6, `[3]` level, `[4]` peaking on, `[7:5]` exposure assist 0..4) + `u8 drp` DR+ shoulder (`[2:0]` knee `0` Auto / `1..7` = 30..90%, `[4:3]` shape `0` Moderate / `1` Even / `2` Soft / `3` Follow Curve, `[6:5]` highlight limit `0` / `-0.25` / `-0.5` / `-1.0 EV`) + pad |
| `0x5C0..0x5C3` | `4 B` | IEEE CRC-32 over `cs[0..0x1C0]` catching torn NOR writes |

On cold boot, `nv_load_copy` checks for **Safe Mode** (`MENU` + `DISP` held across a 20 ms debounce): if held, it skips custom NOR records (`cs_reset()`, disabling Pocket Lock), zeroes custom NVRAM `+0x04..+0x13` (forcing EOS USB & Mechanical shutter), resets extended shooting fields (`P` mode, `Standard`, `0.0 EV`, bracket/grid off, stock `QS1`/`QS2`), & blinks the green LED 3x before continuing boot. Otherwise `nv_load_copy` verifies the `"D2M2"` magic & CRC-32 and resets the full `cs` record on mismatch (no partial repair or legacy migration; run a camera reset after upgrading from older builds). `boot_pocket_lock_hook` snapshots `PLAY`-wake inside `nv_load_copy` (before `nv_init_load` overwrites `M_NV_BLOCK+0x3E4` w/ `0`) and passes through `AEL`, `PLAY`-wake, Safe Mode, & Sigma stock early-boot emergency M6M flashing (`QS` + `MODE` + raw `0x820000` B `FUJITSU!`-headed `I:\C77FRM.bin`/`C78FRM.bin`/`C79FRM.bin` on SD root, `BootMain` DP1M `0xA0165BCE` / DP2M `0xA01659B6` / DP3M `0xA0165ED6`; never rename a `SIGMA.CO`-headed `DPxMVxxx.bin` because stock `0xA000EA88` fails to skip the `0x80` B header). Dynamic Range uses `iq_cur[0][7:6]` (`0=Off, 1=DR200, 2=DR400, 3=DR100+`) w/ HN alpha thresholds shifted right by the same amount & `cap_ring_get_dr` exposure compensation; `iq_cur[1][6]` puts DR200/DR400 on the fitted DR+ shoulder (menu values 4/5) & is cleared w/ any other DR. DR+ knee/shoulder/limit are global (`drp`), not per custom slot. Highlight Protect uses `iq_cur[1][1]`; Auto-Horizon uses bit 0; the native shutter-dial long-exp index uses bits `[5:2]` clamped to `0..9` (inactive unless the dial is at stock 30 s in M/S); MF Distance / DoF off uses bit 7 (`iq_get_mf_dof`)

`BootMain` order (DP1M): `nv_load` -> `nv_load_copy` (`0xA0165B2A`) -> `boot_pocket_lock_hook` (`0xA0165B74`) -> QS + MODE flasher check (`0xA0165BCE`) -> ... -> `labels_boot` (`0xA0165D24`). The flasher, PLAY boot, Safe Mode & QS + MODE all still run `menus_unpack` (ROM data only); Safe Mode & QS + MODE skip the dp2m NOR record (`cs_reset()`), QS + MODE w/o touching the stock block, so a QS + MODE boot that goes on w/o a flash file saves dp2m defaults at the next power-off. Boot keys come from `stock_read_boot_keys`, which decodes the ADC cache that `stock_adc_read` (DP1M `0xA010F79E` / DP2M `0xA010F586` / DP3M `0xA010FAA6`) returns: per channel `0x139..0x1E2` / `0x8F..0x138` / `<= 0x8E` set the high / mid / low bit, ch0 -> 31/30/29 (`DISP` = 31), ch1 -> 28/27/26 (`AEL`/`QS`/`MENU`), ch2 -> 25/24/23 (`RIGHT` = 23), ch4 mid -> 19 (`MODE`); idle ~`0x3C0` (real DP1M: `3CA 3C6 3D2 000 3B1` for ch0..4, `QS` held ch1 `0x0AE`, `MODE` held ch4 `0x0AC`). At `nv_load_copy` the first ADC scan hasn't landed yet: the cache is all 0 & keys read `0x24800000` (bits 29/26/23, i.e. `MENU` + `RIGHT`), so Safe Mode & QS + MODE never fired on a DP1M. `nv_load_copy` waits for ch0/2/4 to go nonzero (4 ms polls, 100 ms cap; ch1 reads 0 w/ MENU held & ch3 always reads 0), then 20 ms margin. A static BL walk up to the flasher check only reaches `lcd_wake_hook`, `nv_load_copy`, the pocket hook & `str_hook`/`icon_hook` (low-battery message), not counting indirect calls & other tasks

Camera reset (`Setup P4` row 1, `Screen 0x1D`) has two modes, picked by a stock halfword flag (DP1M handler `0xA0059542` / flag `0xA07F2B20`, DP2M `0xA005932E` / `0xA07F23D0`, DP3M `0xA0059852` / `0xA07F2F00`):

- default, *Reset Capture Settings (Blue Tab)*: **Yes** only restores the stock capture block (`NV_CUR`, `+0x3C`). The dp2m bytes `+0x04..+0x13`, `QS1`/`QS2` (`+0x108`) & the `cs` record above survive
- **AEL** in the dialog sets the flag to `1` -> *Reset all camera settings to factory defaults? / Reset all settings except Date / Time*. **Yes** then calls `nv_reset`, whose defaults copy (`M_NV_RESET_SITE`) runs `nv_reset_copy`: whole stock block from ROM, `cs_reset()` (the `cs` record above to defaults) & `df_nr_sync()`. LV & QS pick it up w/o a reboot

Two ways to clear dp2m state on the camera:

- **AEL** full reset (above): everything except date/time back to factory, incl. language (English)
- **Safe Mode** (`MENU` + `DISP` at power-on): `cs_reset()` + `+0x04..+0x13` zeroed + the handful of shooting fields & `QS1`/`QS2` listed above. Language, date/time & the rest of the stock block are kept. Only RAM changes at boot; NOR gets it at the next stock flush (normal power-off, `0xA016997C` on DP1M), so a camera that dies before that loads the old record again unless the keys are held again

Imported `LUT1..8.BIN` stay on the card either way

### 3.5 UI

- `Get_Menu_Table` `0xA004CD08(id)`. Rows are 32 B: w0 row id (submenu id on page rows), w1 `0x01000000 | 110x70 QS icon`, w2 `(76x26 OSD icon << 16) | 54x42 strip icon`, w3 `sid << 16`, w4 value, w5 getter `| 1`, w6 setter `| 1`, w7 extra handler. Pages clip beyond 6 rows
- Strings: `0xA0044AAC(sid, lang)` = `*(0xA07DF144 + sid * 0x44 + lang * 4)`, 672 stock sids × 17 languages (`M_UI_STR_TBL`). `dp2m_str` serves suffix-shared sids from 672 (English, or Simplified Chinese `dp2m_zh_pool` from `data/zh.tsv` in lang 7, plus 5 stock sid overrides `319, 463, 465, 507, 508`) and falls back to English (lang 0) for stock sids whose localized pointer is NULL (19 entries in sids `542..671`) or blank in languages 2..16
- Screens: handler `*(0xA07DEB28 + 4 * id)`, opened w/ `0xA0042AEC(1, id)`. LV 21 (`0x15`), MODE 23 (`0x17`), PB 25 (`0x19`), QS 26 (`0x1A`), MENU 27 (`0x1B`), Custom Mode Setting 31 (`0x1F`), DOOM 33 (`0x21`), Focus Settings 34 (`0x22`), Grid Segment Display 35 (`0x23`), Live View 36 (`0x24`), Lens & Shutter 37 (`0x25`), Image Processing 38 (`0x26`), Focus Bracketing 39 (`0x27`), AEL Custom 40 (`0x28`), Color Mode 41 (`0x29`), Import .cube LUT 42 (`0x2A`), Display & Power 43 (`0x2B`)
- **4-Bank Quick Set (`QS1..QS4`)**: 4 banks × 4 slots = 16 customizable slots (`QS1` Blue `0x27`, `QS2` Orange `0x33`, `QS3` Green `0x34`, `QS4` Red `0x2B`). `QS1`/`QS2` persist in stock NVRAM `+0x108`; `QS3`/`QS4` persist in `cs.qs` (NOR `0x57C`, defaults: `QS3` = Grain / Paper / Grid / Filter Strength, `QS4` = Match LV Mask / X3 Fill / Film Engine / Halation; Aspect Mask, Electronic Level, Focus Peaking, Exposure Assist, Highlight Diffusion, Quartz Date, Shutter Mode, & Dynamic Range are also assignable). QS commits the setter on every step & draws only icons (w1 low for the value, w2 low in the strip; `QS Caption` (`prefs[12:11]`) draws a focused-slot caption in overview & dial preview: `Auto` (default: `Below Cross` in Simplified Chinese lang 7, Off in other languages), or explicit `Below Cross` (`"<item>: <value>"` at `(150..490, 358..390)`), `Lower Left` (`(6..230, 318..382)`), / `Upper Left` (`(6..230, 8..72)`) in any language). `qs_draw_open` & `qs_draw_hook` (per-model sites in `ModelSpec`) keep the full 4-slot overview visible on QS open, bank flip, and D-pad slot navigation (`key 2..5`), and auto-hide the central grid **only** while actively turning the command dial (`key 0x20/0x40`) on live-preview items (`0x06` WB, `0x09` Color Mode, `0x0A..0x0C` Contrast/Sharpness/Saturation, `M_MENU_GRID` / `MENU_ASPECT` / `MENU_LEVEL` / `MENU_PEAKSENS` / `MENU_EXPOSURE_HUD` w/ live ARGB overlay preview, `MENU_PAPER` Print/Darkroom Paper, `MENU_CM_EFFECT` Filter Strength). While hidden, `qs_draw_dpad_bar` draws a **borderless** right-edge 4-slot guide (`x=550..639, y=92..332`, right-edge bank-accent bar at `x=634..639`) & the bottom value strip (or live horizontal `-1.0..±0.0..+1.0` slider bar for `MENU_CM_EFFECT`), and `qs_idle_poll` (polled via `sw28_guard_hook`) automatically restores the full 4-slot overview after `1.8 s` of dial inactivity (cancelled cleanly on `qs_close_hook`). `qs_sanitize_nv` (called once on boot in `nv_load_copy`) restores invalid/corrupt QS slots from `M_NV_DEFAULTS + 0x108` and sanitizes `+0x04..+0x13`. `Screen 0x43` (Picture Settings) is extended to 4 rows (`Contrast`, `Sharpness`, `Saturation`, `Filter Strength -1.0..±0.0..+1.0`). Color Mode lives at `Shoot P2` (`0x0F`) row 0 and opens the integrated `Screen 0x29`: `Import .cube LUT` at row 0 (`Screen 0x2A`), then Favorites / On / Off; OK selects & applies the focused mode and pops, the command dial cycles `Off -> On -> Favorite`, and Left/Right reorders favorites or pages by 6. `Highlight Diffusion` above `Halation` on `Film` (rows 3..4), `Shoot P4` (`0x10`) keeps 5 stock rows & adds `Match LV Mask` at row 3 right below `Grid Segment Display` (`Screen 0x23`, `MENU_LV_OVERLAYS`: 6 rows `Grid Lines` / `Aspect Mask` / `Electronic Level` / `Focus Peaking` Off/On / `Exposure Assist` / `Center Mark`), `Shoot P5` (`0x11`) extends `AEL Button Settings` (`menu 0x23`) with row 3 `Custom` (value `3` -> `Screen 0x28`, `MENU_AEL_CUSTOM`: `Tap Toggle` + `Hold + Dial`, driven on LV by `lv_key_hook` at `M_LV_KEY_SITE`, `ael_idle_poll`, and `ael_lv_commit_hook` at `M_LV_COMMIT1..4_SITE` rendering a 1.4 s OSD0 status pill at `(128..512, 44..76)` & zero-overdraw native outline `"DIAL"` indicator at `(552..634, 42..68)`) & keeps stock `Speed Priority AF` at row 3. `Focus Settings` (`Screen 0x22`, `MENU_FOCUSING`: 8 rows `AF Limit Mode` / `Focus Ring Control` / `Auto Magnification` / `Focus Peaking Mode` / `MF Distance / DoF` / `AF-S Priority` / `Snap Focus` / `Focus Bracketing` -> `Screen 0x27`) opens from row 5, `Play P2` (`0x13`) stays stock (4 rows), `Setup P1` (`0x14`) drops `Sound Settings` & places `Live View` (`Screen 0x24`, `MENU_LV_SETTINGS`: 6 rows `Outer Frame`, `Zebra Pattern Level`, `Zebra Pattern Color`, `Focus Peaking Level`, `Focus Peaking Color`, `Night Vision LV`) at row 3, `LCD Wake Delay` at row 4, & `USB Mode` (`EOS` / `PTP` / `MSC`) at row 5, `Setup P2` (`0x15`) keeps `File Name` & `File Numbering` then places `Extended EXIF` at row 2, `Image Processing` (`Screen 0x26`, `MENU_IQ_PIPE`: 9 rows `Chroma NR`, `Luma NR`, `Sharpness Mode`, `Dynamic Range`, `DR+ Knee`, `DR+ Shoulder`, `DR+ Highlight Limit`, `Highlight Protect`, `X3F Compatibility Mode`) at row 3, `Lens & Shutter` (`Screen 0x25`, `MENU_LENS_SHUTTER`: 5 rows `Vignette Comp.`, `Distortion Correction`, `Shutter Mode`, `Long Exposure NR`, `Auto Horizon`) at row 4, & `Display & Power` (`Screen 0x2B`, `MENU_DISP_POWER`: 6 rows `LCD Brightness` (`-5..+5`), `LCD Off`, `Auto Power Off`, `Pocket Lock`, `QS Caption` (`0x190`, `prefs[12:11]`), `Disable Dial/Encoder` (`0x191`, `prefs[13]`)) at row 5, `Setup P3` (`0x16`) puts `Sound Settings` at row 0 (replacing `Video Mode`) & `Quartz Date` at row 4 below `Date / Time`, and `Setup P4` (`0x17`) exposes `Imager Temp` / `Shutter Count` / `AEL Screenshot` / `DOOM` (`Screen 0x21`). QS labels shorten Filter Strength to `FFX` (`FFX -1.0..+1.0`). Capture-only items keep the full 4-slot QS grid visible. The main menu commits on OK or right & shows the w2-low icon, or the sid text when it is 0
- Icons: `0xA0042AAC(id)` for ids 1..0x1A1 (table `0xA07DD784`); 8 bpp indices 0..16 (0 transparent, 1 white fill, 16 black outline), blitted by `0xA0040DD8` into the index plane `0xA2130000` (CLUT `0xA07DEC54`)
- Text: `0xA0042684`, engine 0 ("BP4" outline fonts) only, line buffer `0xA093A514`; `labels.c` cold renders take `0.27M..3.11M` emulated instructions (`41` cached)
- Film page: inserted as menu page 2 in the page template & live list (menu state `0xA07F22D2 + 0x14` / `+ 0x3C`; menu entry copies the template, now 11 pages); page-to-tab-group `0xA0058994` is hooked; tab geometry `0xA04F3100` (stock 56 px per tab, 52 px w/ 11 pages)
- File color mode: the M6M writes the Sigma maker note for JPG & X3F (`0xA0148442`). Its color mode switch (`0xA0148CF8`, cm at ctx `+0x8E`) writes tag 0x3D (11 B, `0xA07F7D78`) & tag 0x59 (15 chars + NUL = 16 B, `0xA07F8320`, copied into X3F `PROP:CM_DESC` at `0xA014AB5A`) & defaults to `"Standard"`. Playback parses tag 0x3D by prefix (`strncmp`) into info `+0x157` (JPG `0xA0147938`, X3F `0xA0132E9A`; unknown → 0). dp2m writes `"Film NN"` (NN = cm - 9) & the film name for films & maps `"Film NN"` back in both parsers; stock modes are unchanged. When `Setup P2 > Image Processing > X3F Compatibility Mode` (`cs.prefs[10]`, `On` by default) is `On`, `x3f_save_hook` (`M_X3F_SAVE_SITE`) sets `x3f_compat_active` around `stock_x3f_save` so `mn_cm_hook` falls through to stock `"Standard"` for X3F while standalone JPEGs retain full film metadata
- Saved JPEG develop EXIF (`firmware/m6m/capture/exif.c`): 8-entry burst ring (`dev_ring`, keyed by 8 B RTC `meta - 0x22` == `job + 0x66` + `cm`, NVRAM fallback); `jpg_save1_hook` / `jpg_save2_hook` wrap saves w/ `exif_prepare` / `exif_restore`. Pure-stock shots bypass; custom/FX shots write `MakerNote:X3FillLight` (`0x0012` SRATIONAL: `0/10`, `+5/10`, `+10/10`, `-5/10`) & append 2 B-aligned `IFD0:0x010E` (`ImageDescription`) + `ExifIFD:0x9286` (`UserComment`, `"ASCII\0\0\0"`) at the APP1 tail via `app1_len_hook` (`M_APP1_SRGB_SITE` / `M_APP1_ARGB_SITE`) & `save1_pad32_hook` (`M_SAVE1_PAD32_SITE`, D-cache clean before `stock_file_write`), falling back to inline template buffers on `jpg_save2` or `> 0xFFFF` APP1 & restoring static RAM templates post-save (X3F untouched)

### 3.6 Live view

- Refresh `0xA003A180`: gamma only on an LV mode change; the mono routine (`0xA003A1E6`) on a mode change or when the color-dirty flag (`0xA07B1398 + 2`, set by `0xA003A260`) is set; the color matrix (`0xA003A20A`) on every call. dp2m re-applies the film tone curve from the mono call site, so curves follow mode & paper changes live
- **Gamma** `0xA009D940` (`Im_B2Y_Set_Gamma_Table`): call w/ `ch = 0` & keep `ctrl_ptr[1] = 0` (`MMIO[0x60020700] = 0x0800`). `0x0801` (GMACTL bit 0) causes highlight speckling & blotchy banding
- **Color matrix** `0xA009C334` (`Im_B2Y_Set_Color_Matrix`): set BT.601 Y weights `{0x004D, 0x0096, 0x001D}` at `m[9..11]` & `m[12] = 2 << 8`. Normalize film CMCM rows to unit mean gain (1024) to keep the 10-bit B2Y SNR, & evaluate the 18-knot tone curve at `x_lin * gain`
- **Composable Overlays (`hud.c`, `cs.ov`)**: framing grid (`0..6` stock + `7` Diagonal), `Aspect Mask` (`Off` / `21:9 XPan` / `16:9 Cinema` / `1:1 Square` / `7:6` / `4:3` / `A Size`, w/ Semi-transparent or Black `Outer Frame`), `Electronic Level`, `Focus Peaking` (`Off` / `Low` / `Medium` / `High` / `Auto`), `Exposure Assist` (`Off` / `Zebra Pattern` / `RGB Histogram` / `False Color (IRE)` / `Luma Waveform`), & `Center Mark` (`Off` / `Dot` `4×4` / `Cross` `15×15` at `(320, 212)`, surviving stock `[ ]` AF bracket redraws via `af_box_save_hook`) compose independently in a single ARGB4444 pass. Focus peaking (`draw_peaking_hw`) accelerates edge detection on Milbeaut `Im_REC0` Mode 7 `Edge_Out` (640×212 signed 3×3 Laplacian + 256-entry threshold LUT, blitted by `peaking_blit_mask_arm`; physical DP2M LV sensor `fcnt` `28.77 fps` on vs `29.76 fps` off), falling back transparently to `draw_peaking_arm` whenever `REC0ch` is owned by Playback/QV. Because stock LV only polls `(4, 2)` via Timer 4 (100 ms) + the UI poll task (`dly_tsk(100)`), `lv_ycap_hook` (`M_LV_YCAP_SITE`, LV RTOS task) drives frame-locked `(4, 2)` wakes through `lv_hud_frame_notify(fcnt)` paced by `lv_hud_pace` (0 idle fast-skip, 1 every frame for active/zoomed peaking, 2 every 2nd frame for false color / level, 4 every 4th frame for zebras/hist/waveform), coalesced via `lv_hud_pending` (cleared in `ael_lv_commit_hook` w/ 4-frame self-heal, stopped in `ael_leave_lv`, non-LV, `DISP == 3`, & unzoomed `DISP == 2`). Live-view overlays gate off in `DISP == 3` (LCD Off) & run peaking at 30 Hz (`fcnt >> 0`), false color & level at 15 Hz, zebras/hist/waveform at 7.5 Hz (`fcnt >> 2`), & suppressed peaking at 0 Hz; `hud_hist_accum` indexes exact YUV420 `320×213` chroma rows. Tear-free LV DuoTone (`lv_duotone_hook` at `M_LV_DUO1..3_SITE` -> `duotone_yuv420_arm` in `arm/hud.S`) remaps quiescent YUV420 `Cb`/`Cr` back-buffers before DISP flip (skipped on non-DuoTone modes & `DISP == 3`). Emulated ARM946E-S hot-hook instruction counts (`dp2m bench`): `lv_cmcm_hook` `2,768`, `lv_gamma_hook` `109`, `draw_zebras_arm` `87,580`, `draw_histogram_arm` `102,722`, `draw_false_color_arm` `202,263`, `grid_draw_hook(11)` HW peaking `326,787` (SW `draw_peaking_arm` `395,045`)
- **Stock `DISP` Mode 3 & Playback Exposure Warning**: stock Live View `DISP` cycles `0=Icons -> 1=Icons+Hist -> 2=Hide Icons -> 3=LCD Off -> 4=View Finder` (temp blank w/ 3 s auto-reblank via `TEMP_MODE_WAKE_3S`); `LCD Wake Delay` (`Setup P1` row 4, `NV_PEAKSENS[6]`: `3 sec.` / `0 sec.`) hooks all 5 non-escape `TEMP_MODE_WAKE_3S` sites (`lcd_wake_hook`) to suppress temporary wake on shutter/dial/D-pad/MF-ring input when `0 sec.` && `SCREEN_LV && disp==3` while leaving `DISP`/`MENU`/`PLAY`/`QS`/`AEL` unconditional escapes intact. Stock Playback Menu P2 / `OK` shortcut already provides native HW `Exposure Warning` (overexposure highlight blink at `Y >= 240`)

### 3.7 Backports & peripherals

- **ISO 50**: payload copies of the ISO menus `0xA07EAC8C` / `0xA07EADAC` (pool words `0xA004D3DC` / `0xA004D3E0`) & Auto-ISO Lower-limit menus `0xA07EB04C` / `0xA07EB14C` (`0xD2`, pool words `0xA004D3EC` / `0xA004D3F0`) add an ISO 50 row (id `0x157`, stock icons `0x12B`/`0x070`/`0x175`, value 1, sid 53). The 1-EV clamp at `0xA003F2CC` lets value 1 pass; `0xA003F30A` (next 1-EV step up for bumping `0xD3`) maps 1 → 5 (ISO 200, lowest `0xD3` row). For Auto-ISO, `0xA000D5B6` lowers the initial Sv clamp target from 5.0 to 4.0 (identical to stock for min ≥ ISO 100), `autoiso_sv_step` (`0xA000D844`/`D8BA`/`D9AA`/`D9F0`) jumps `4.0 → 5.0` by 1.0 EV so 1/3-EV mode never lands on unsupported ISO 64/80, `0xA000D5D4` starts `sv_to_iso_idx` at index 1, & `0xA000D7C0` fixes `ae_commit_solved_iso` table entry `[1]` from 2 to 1 so value 1 (speed 50, IPC `0x18`, M5 `LinLUTs50`, EXIF 50) reaches capture
- **5-shot bracketing**: stock `0xA0168100` already returns 5 shots for bracket orders 4, 6 & 7 (stored at `0xA09396DF`). The hook in `Get_Bkt_EV_Q16` (`0xA0002FE4`) returns Q16 APEX offsets in steps of `((i32 *)0xA0176F14)[*(u16 *)0xA07FBE5A]`: order 4 `[0, +2, +1, -1, -2]`, 6 `[+2, +1, 0, -1, -2]`, 7 `[-2, -1, 0, +1, +2]`
- **Extended exposure compensation (`±5.0 EV`)**: `firmware/m6m/expcomp.c` (in `EOS`) keeps stock NVRAM byte `0xA09396E8` backward-compatible (`0..18` = `-3.0..+3.0 EV`, default `9 = 0.0 EV`; `19..24` = `+3.3..+5.0 EV`; `25..30` = `-5.0..-3.3 EV`). Repoints `ev_q16_tbl` (`0xA0002EB8`), `ev_ae_tbl` (`0xA003ED58`), & `ev_str_tbl` (`0xA016B90C`) to 31-entry tables; replaces all 6 dial inc/dec call sites (`0xA016A3D2`/`402`/`4C4`/`4F4`, `0xA016D25E`/`34C`); hooks EXIF ExposureBias (`0xA003B70A` → `ev_steps`, feeding stock `0xA00025CE` → `0xA0001FCA` which natively supports `-19..+19` third-stops); hooks LV EV OSD (`0xA016BECC` → `ev_osd_str_hook` in `hooks.S`) to display `"-5.0"`..`"+5.0"` in P/A/S modes while keeping stock Manual-mode `±3.0` blinking warnings; & clamps flash metering (`0xA001BC08`/`BCFA`) & USB (`0xA003F914`) back to `0..18`
- **ISO-auto min shutter**: A mode `0xA000D83E` (stock `0x0005AAAA`, about 1/50.8 s) uses the configured APEX Tv; P mode `0xA000D9A2` / `0xA000D9E8` (stock `0x00090000`) uses that Tv + 3 EV
- **Accelerometer**: MEMSIC MXC6226XC (I2C `0x15`), signed 8-bit X / Y getters `0xA001A38E` / `0xA001A3A2`
- **Overlay**: 640×480 BE RGBA4444 (`R:12..15, G:8..11, B:4..7, A:0..3`) at `0xA21D8C00`, fill `0xA00419A6` (uses Milbeaut 2D DMA `0xA00B1870` when `rgba == 0 && (x & 7) == 0 && (w & 15) == 0`), flush `0xA0041C7A`
- **Focus Settings suite (`firmware/m6m/focus.c`, `Screen 0x22`)**: stock `Speed Priority AF` remains on `Shoot P5` row 3 while `AF Limit Mode` (`Screen 0x1C`, unlocked on DP1M `-516` / DP2M `-691`, native on DP3M, w/ `af_custom_bounds` clamping `[M_AF_MFD_PULSE, -40]` / `[near + 1, 0]`) sits at row 0 of the submenu alongside `Focus Ring Control` (IRQ-safe atomic ring count drain via `svc #7`/`svc #6`, count zeroed after the stock ring open since Linear skips the stock clear that drops the stray `±1` a re-open leaves (kept, it aborted every `AF+MF` AF after the first), pure-MF deadband bypass, velocity-independent linear throw clamped to per-model hard stops `[M_FOCUS_HARD_NEAR, M_FOCUS_HARD_FAR]`), `Auto Magnification` (MF-only: never arms unless `stock_get_focus_mode() == 4`, so AF / `AF+MF` never auto-magnifies, while the gate otherwise stays stock so `AF+MF` keeps its S1-held loupe; in pure MF triggers stock MF loupe on ring turn for `1 sec.`/`2 sec.`/`5 sec.`/`Hold` while suppressing stock 1.35s `ev3` so focus coil still sleeps, and `MF_Spot_Task` State 2 `ev2` OK / `ev4` S1 half-press down exit back to 1x LV), `Focus Peaking Mode` (`Always`, `MF Only`, or `Zoom Only`), `MF Distance / DoF` (live numeric distance & hyperfocal DoF readout above MF widget `0x07` in `m`/`ft` using pure 32-bit math & `stock_lens_dist_mm_f64` -> `stock_d2i`), `AF-S Priority` (`Release` vs `Focus`, gating S2 on `AF_GetResult()==1` w/ MF/Movie/`flags&0x20` bypasses), `Snap Focus` (event-driven 70 ms S1 grace wait on `flg 0x3A` bit 1 at `M_SNAP_S1_SITE` + S2 press ISR `snap_s2_isr_hook` at `M_SNAP_S2_ISR_SITE` setting `flg 0x3A` bit 1 when S1 AF is un-locked, waking fast full presses w/o starting AF and aborting mid-hunt AF via stock `af_stop` so S2 `M_SNAP_S2_SITE_*` snaps to calibrated pulse), & `OK Shortcut` factory default patched to `Magnify` (`NV_DEFAULTS + 0x100 = 0x0006`)
- **Truly-silent Electronic Shutter (`firmware/m6m/shutter.c`, `hooks.S`)**: `Lens & Shutter` (`Screen 0x25`) exposes `Shutter Mode` (`Mechanical` / `Electronic`, `NV_EXIF_META[3]`). When `Electronic` is selected and flash is inactive (`stock_flash_active() == 0`), `shutter_mode_hook` requests `RollingShutter` (`3`) and `roll_close_hook` (`M_ROLL_CLOSE_SITE`) skips `stock_shutter_close(1)` after F20 readout + FPGA stop so the leaf shutter stays open (zero acoustic click, `+0` shutter count). If Long Exposure NR follows with a genuine dark frame, `dark_pre_close_hook` (`M_DARK_BUSY_SITE`) closes the leaf shutter once before dark exposure
- **Setup page 4 tools**: Imager Temp (stock hidden screen), Shutter Count, AEL Screenshot, & DOOM (on-camera `.cube` LUT import and favorite ordering live inside `Shoot P2 > Color Mode`)
- **DR+ settings**: `Image Processing` (`Setup P2` row 3, `MENU_IQ_PIPE`, 9 rows) adds `DR+ Knee` (`0x18D`: `Auto`, `30%`..`90%`), `DR+ Shoulder` (`0x18E`: `Even`, `Moderate`, `Soft`, `Follow Curve`) & `DR+ Highlight Limit` (`0x18F`: `0 EV`..`-1.0 EV`) after `Dynamic Range`
- **USB MSC-BOT, iOS-native PTP, & Canon EOS tethering (`firmware/m6m/ptp.c`, `eos.c`, `hooks.S`)**: `Setup P1` row 5 exposes persistent `USB Mode` (`MSC` / `PTP` / `EOS`, `NV_ZEBRALVL[7:6]`). In `MSC` mode, Phase 1 patches hide unused EP3 from MSC descriptors, zero illegal Bulk-IN `bInterval`, and fix BOT 6.7.1 unsupported-opcode / `0x1E PREVENT/ALLOW` handling. In `PTP`/`EOS` modes (`usb_mode_hook` + `M_USB_MODE1_ARG` `0x2001 -> 0x2000`), the camera launches standalone PTP (class `3`, no DPS/PictBridge task `0x1F`) with zeroed Bulk `bInterval` (FS IN/OUT, HS IN), Still Image EP0 class-request handling (`usb_ep0_class_req_hook`: `0x67 GetDeviceStatus` -> 4 B OK, `0x66 DeviceReset` -> `stock_ptp_reset`, `0x64 Cancel`, STALL unknown), class `2`/`3` bus-reset & disconnect `ptp_reset` (`usb_ptp_reset_hook`), multi-folder DCF `GetObjectHandles`/`GetNumObjects` (`ptp_collect_handles_hook`), clean `GetDeviceInfo` (`ptp_get_devinfo_hook`), 64-bit SDXC `GetStorageInfo` (`ptp_get_storage_info_hook`), `0x9501..0x9506` live debug/FPGA/imager/USB-flasher bridge (`dp2m cam flash <DPxMVxxx.bin> [--confirm]` via `0x9505` + `0x9504(1, 0x3B)` / `0x9504(2, 4, 0x12)`), and Canon EOS Live View / remote capture in `EOS` mode

### 3.8 Capture IPC (`cmd 0x20`)

Stock `0xA0035FCE` remaps `meta[+0x1E]` into the low nibble of `cmd[8]` (table `0xA0035FFA`: 3→0, 4→1, 5→2, 6→3, 7→4, 2→5, 1→6, 8→7, else 0), clamps `meta[+0x1D]` to `0..1` & zeroes `cmd[5]` / `cmd[6]`. The hook at `0xA00360A2` (`ipc_hook` in `firmware/m6m/hooks.S`, `ipc_pack` in `firmware/m6m/ui/ui.c`) keeps the live `r1` (`1.0f`) & packs:
- `cmd[5]`: full 8-bit `packed_cm` (`1..233`):
  - `1..8`: stock modes
  - `9..13`: Quattro modes (FOV Classic Yellow, Cinema, Sunset Red, Forest Green, Teal & Orange)
  - `14..17`: 4 layer-direct Wratten optical filter monochrome modes (Yellow #8, Orange #21, Red #25, Green #11)
  - `19..22`: 4 reversal films
  - `23..150`: `23 + neg_idx * 8 + paper_idx` (16 negative films × 8 print papers)
  - `151..190`: `151 + bw_idx * 8 + paper_idx` (5 B&W stocks × 8 darkroom papers/toners)
  - `191..198`: SD-card custom 3D LUTs (`D:\LUT1.BIN..D:\LUT8.BIN`)
  - `199..214`: 16 paperless color negative stocks (`Flat Scan` / `Raw Negative`, Bank A CMCM & packed `512 B` 1D LUTs)
  - `215..219`: 5 paperless B&W negative stocks (`Flat Scan` / `Raw Negative`, Bank A CMCM & packed `512 B` 1D LUTs)
  - `220..224`: Sigma fp/BF color looks (`Powder Blue`, `Warm Gold`, `Rich`, `Calm`, `709 Look`)
  - `225..232`: 8 Sigma fp `DuoTone` palettes (`#1..#6, #8, #9`)
  - `233`: True Mono top-layer Foveon monochrome (`PACKED_TRUE_MONO`)
- `cmd[6]`: `(no_paper << 7) | (fill << 5) | (fx << 2) | cs` (`cs`: `1=sRGB, 2=AdobeRGB`; `fill`: `0..3`; `no_paper`: `1` for `Flat Scan` (9) or `Raw Negative` (10), forcing identity MCAS & disabling 3D LUT), stored by M5Slave `ipc_unpack` in `slot+0x14C` bits `[7:0]`. `fx` holds three bits:
  - bit 0: when `no_paper == 0`, 3D LUT engine (`19..150` film LUTs, `191..198` SD LUTs; ignored by other modes); when `no_paper == 1`, `raw_neg` (`0` = Flat Scan positive, `1` = Raw Negative post-pass inversion via `VA_NEG_INV_SUB` after fill, halation & grain)
  - bit 1: film grain (skipped by `VA_NEG_META_SUB` when effective `grain_amp == 0`)
  - bit 2: halation (needs effective `halo_gain > 0`)
  - Grain & halation also run on the HW color path (bit 0 clear). B&W toners (`151..190`) & X3 Fill always apply. SD-LUT modes load `D:\LUTn.BIN` whenever any `fx` bit is set (its header supplies grain/halation params). The hook leaves the stock HW JPEG path untouched if no stage is active
- `cmd[0x0C]` (staged at caller `sp+0x04`): `(halo_lvl << 6) | (grain_lvl << 4) | (crop << 1) | adobe_bit`:
  - bit 0: stock ColorSpace bit
  - bits `[3:1]`: active aspect crop enum (`0` none, `1=21:9`, `2=16:9`, `3=1:1`, `4=7:6`, `5=4:3`, `6=√2:1`) when `NV_SAVED_CROP == 1` & the active LV grid is an aspect mask (`8, 9, 10, 15, 16, 18`)
  - bits `[5:4]`: `grain_lvl` (`0` = Auto per-stock, `1..3` = Low/Medium/High override from `VA_FX_LEVELS[1..3]`)
  - bits `[7:6]`: `halo_lvl` (`0` = Auto per-stock, `1..3` = Low/Medium/High override from `VA_FX_LEVELS[5..7]`)
  - M5Slave `ipc_unpack` stores `(cmd[0x0C] >> 1) & 0x7F` shifted left 8 into `slot+0x14C` (`[10:8]=crop`, `[12:11]=grain_lvl`, `[14:13]=halo_lvl`). `spatial.fr80` passes `crop` via `SCRATCH_CROP_MODE` (`0x80104544`) to `crop_enc` (`0x4D4120` → `0x5D4A40`) to crop the hardware JPEG `jcfg` width/height & plane pointers while keeping stock strides, & `crop_prev` (`0x4D73D2` → `0x5D4B40`) mattes the 640×480 preview. On M6M, `jpg_save1_hook` / `jpg_save2_hook` (`0xA01434D6` / `0xA01434E0` in `firmware/m6m/ui/ui.c`) parse the encoded JPEG SOF0 header & sync `meta+4/+6` (`job+0x1C/+0x1E`) before `0xA0148036` writes EXIF `PixelXDimension`/`PixelYDimension` (leaving X3F untouched); M5 `exif_cs` (`0x5147C4` → `0x5D4C80`) also masks `slot+0x14C` & updates its SD15-era EXIF struct

- `cmd[0x23]` (`M_IPC_FX23_SITE` -> `ipc_fx23_hook`): packs `(strength << 4) | (hdf_lvl << 1) | (stock_flag & 1)` (`NV_CM_EFFECT` clamped `<= 10`; `hdf_lvl` = `NV_EXTRA_FX[1:0]` when `(NV_EXTRA_FX & 0x7F) <= 0x73`). M5Slave `VA_IPC_UNPK_EXT` masks bit 0 back into `job+0x15`, stores `strength` (`0..10`) into `slot+0x14C[18:15]` (mirrored to `SCRATCH_STRENGTH` `0x80104548` by `str_cs_set`), and stores `hdf_lvl` (`0..3`) into `slot+0x14C[20:19]`
- `cmd[0x2E..0x34]` (UART TX length extended `0x2E -> 0x35` via `hooks.S`, checksum at `sp+0x37`; full bit map in `crates/dp2m-emu/src/ipc.rs`, round-tripped M6M -> FR80 by `crates/dp2m/tests/integration/ipc.rs`):
  - `cmd[0x2E..0x30]`: 3-byte little-endian word packing 19-bit Quartz Date (`bits[2:0]=fmt 1..4`, `bits[9:3]=yy_off 0..99`, `bits[13:10]=mm 1..12`, `bits[18:14]=dd 1..31`; `0` = Off), 2-bit Vignette Comp. (`bits[20:19]` = `0..3`), & 1-bit Distortion Correction (`bit[22]` -> `slot+0x14C[24]`). `VA_IPC_UNPK_EXT` unpacks directly into `slot+0x14C` and `SCRATCH_QUARTZ_DATE` (`0x8010454C`) for `VA_QUARTZ_IMPRINT` (`quartz.fr80`, skipped on X3F & Raw Negative).
  - `cmd[0x31..0x32]`: `cmd[0x31]` = 8-bit `iq_pipe` (`[1:0]` Chroma NR, `[3:2]` Luma NR, `[5:4]` Sharpness Mode, `[7:6]` linear DR200/DR400 shift `0..2`), `cmd[0x32]` bit 0 = DR+ fit (IQ word bit 8, latched w/ `dr_shift` in the capture ring as bit 2; w/ `dr_shift` 0 = DR100+), latched per slot into `SCRATCH_JOB_IQ[slot & 15]` (`0x80104840`) with `"IQ"` (`0x4951`) cold-boot magic by `iq_ipc_ext`.
  - `cmd[0x33]`: signed 6-bit Auto-Horizon `roll_q` (`-31..+31` in bits `[5:0]`), merged into `slot+0x14C[31:26]`.
  - `cmd[0x34]`: `cs.drp` in `[6:0]`, sent w/ every capture; `iq_ipc_ext` masks `& 0x7F` into IQ word `[15:9]` & `iq_dr_fit` reads it when fit is set.

### 3.9 Real-Silicon HIL Bridge (`0x9501..0x9506`) & Hardware Quirks

Verified on physical DP2M silicon (`firmware/m6m/ptp.c`, `eos.c`, `crates/dp2m/src/cam.rs`):
- **`stock_mdf_read` EOF convention**: ARM FAT read (`0xA00B860C..0xA00B869C`) returns **`-501` (`MDF_ERR_EOF`, `mvn r0, #500`)** with `*got = 0` when `cur_pos >= file_size`, rather than POSIX `rc = 0, got = 0`. Both `0x9505` `FINISH_VERIFY` and `D2AP` applet `fread` (`firmware/doom/libc_dp2m.c`) treat `rc == -501 && got == 0` as clean EOF (mirrored in `dp2m-emu`).
- **MPU-safe MMIO whitelist (`dbg_mmio_ok`, `0x9502`/`0x9503` with `--mmio`)**: MPU Region 4 (`0x40000000..0x5FFFFFFF`) and Region 5 (`0xD0000000..0xDFFFFFFF`) have `AP = 0` (data abort). Safe uncached MMIO windows under Region 0 are `0x60000000..0x60100000` (Milbeaut ISP, incl. `Im_REC` and `Im_DISP`), `0x74000000..0x74100000` (Companion FPGA parallel bus), `0x90000000..0x90010000` (Board GPIO), and `0xC0000000..0xD0000000` (Peripherals / F_USB20 / SDIO). ITCM reads via `0x9502` clamp to `0x00000000..0x00001000`.
- **`0x9505` USB Firmware Stager + `0x9504` Screen `0x3B` Updater Contract**: `dp2m cam flash` validates package structure, model match, exact byte length, and M5 checksum locally before transfer, streams `DPxMVxxx.bin` in 63 KiB chunks (`0xFC00` B -> `64,524` B with 12 B PTP header, strictly inside the exact 64 KiB stock `tx` buffer before live PTP descriptors at `tx + 0x10000`, with a 512 B USB packet guard and avoiding `(len + 12) % 64 == 0` ZLP ambiguity) to `I:\DPxMVxxx.bin`, and verifies full SD read-back length + IEEE CRC-32 with D-cache invalidation. Opening stock Firmware Update screen `0x3B` (`0x9504(1, 0x3B)`) runs the stock pre-flight check (big-endian `UPD_STATE` at DP1M `0xA07F2F3A`, DP2M `0xA07F27EA`, DP3M `0xA07F331A`, with `u16 can_update` at `+0x06` and `u32 err_code` at `+0x14`; dialog defaults to `"No"`). `dp2m cam flash --confirm` polls `UPD_STATE` until `can_update != 0` (fast-failing on any non-zero `err_code` bit) before posting `0x9504(2, 4, 0x12)`. Stock pre-flight (`0xA005FD1C` on DP2M) rejects USB cable bit 31 (`*(u32*)0xA07FAA28 & 0x80000000` -> err `0x08` `"Connecting cable."`) because stock USB is MSC (host mounts SD). `fw_upd_cable_flags_hook` (`M_FW_UPD_CABLE_SITE`) masks bit 31 only when `USB Mode != MSC` (PTP/EOS), preserving MSC, AV (`0x10`), Remote (`0x20`), battery (`0x04`), version (`0x40`), and external-flash (`0x80`) checks. Posting `0x9504(2, 4, 0x12)` triggers stock `0xA000EC62` (reads `I:\DPxMVxxx.bin` into SDRAM `0xAA000000`, writes the NAND staging partition via `0xA012CC00`, flushes NVRAM, and hard-reboots via `0xA007FA38` into the offline IPL bridge updater).
- **`0x9506` Live FPGA & F20 Imager Register RPC & Live HIL Diagnostics (`dp2m cam hil`)**: wraps `stock_fpga_read_reg`/`write_reg` (`0xA0015B0F`/`0xA0015B6F` on DP2M; 244 regs `0x00..0xF3`, CSI ch 1 @ 5.24 MHz) and `stock_imager_read_reg`/`write_reg` (`0xA001863D`/`0xA0018779` on DP2M; 251 regs `0x00..0xFA`, I2C ch 0 `0x2C`), exposed via `dp2m cam fpga|imager <read|write|dump>`. `dp2m cam hil` audits live clocks, MMIO, FPGA/F20 anchors, dark-cache (`M_DARK_CACHE_TABLE`), `cs` CRC-32, & `power_mgr` battery telemetry; `dp2m cam flash` enforces a pre-flash battery gate (`>= 3650 mV`, or `SOC > 60% && >= 3400 mV && OCV >= 3700 mV`).
- **Canon EOS `0xC186` RequestObjectTransfer layout**: matches `libgphoto2` `PTP_cee_OI_*` (`+0x08` handle, `+0x0C` format `0x3801`, `+0x10` reserved `0`, **`+0x14` `ObjectSize`**, `+0x18` reserved `0`, `+0x1C` 16 B filename).
- **USB capture / NVRAM safety**: never poke raw undocumented offsets inside `M_NV_BLOCK + 0x3C` (e.g. `+0x3D`) directly over `0x9503` without calling stock setters; invalid RAM enums can stall the DRAM/M5 develop queue until power-cycled.

### 3.10 Companion FPGA (`XC6SLX25`), Foveon F20 Imager, & Untapped Silicon Notes

Static RE of `DP2MV105.bin` (M6M S3 + M5Slave `Firm.bin`) established the following hardware facts:
- **Spartan-6 XC6SLX25 Companion FPGA (`0x00..0xF3`, CSI ch 1 @ 5.24 MHz, bitstream 20 MHz SelectMAP)**: acts as a RAW frame-buffer & pre-ISP coprocessor with local MCB DDR3 (frame slots `16..31` at stride `0x008A0F00`), hardware frame accumulator (`ACCSHIFT` `0x2B` bits `[7:4]=0x90/0xD0`, `ACCOFFSETR/G/B` `0x2C..0x2E`, `LUTA` `0x38` / `LUTD` data port `0x39`, dark-frame subtraction shift `DFSSHIFT` `0x60` = `0x87` for dark-frame subtraction or `0x38` for factory-gated kind-5 transfer), M5 & M6M color shading (`0xC0..0xCF`, `0xE0..0xF0`), RCPS (`0x80..0xBE`, `ManOfsA/B` `0xAF..0xB2`), and **hardware RGB digital gain (`0x64..0x69` M6M, `0x6A..0x6F` M5)**.
- **Opt-in Cached Long-Exposure DFS (`Long Exposure NR = Cached`, `longexp.c`)**: stock `dark_cache_lookup` (`M_DARK_CACHE_OLD`, 4 × 16 B descriptors at `M_DARK_CACHE_TABLE`, `sem 0x2A`) refuses dark-frame reuse at `exp_us >= 2.5 s` (`0x2625A0`). `dark_cache_commit_hook` (`M_DARK_CACHE_COMMIT_SITE`) arms `cached_dfs` only after a real dark-frame capture commits (so cancelled/aborted dark captures never poison the cache), and `dark_cache_lookup_hook` (`M_DARK_CACHE_SITE`) enables opt-in reuse across `2.5..600 s` when exposure, ISO, readout mode, and frame size match within `±2 °C` and `5 min + exp_s` TTL with all `stride` slot owners free. `cached_dfs_invalidate` clears the cache on boot, every FPGA DDR3 VTT power-off (`M_FPGA_VTT_OFF_SITE`, GPIO `0x90001020` bit 5), Playback (`0x19`), NR change, custom-slot apply, or miss/out-of-range lookup (stock asserts GPIO `0x90001034` bit 3 DDR3 self-refresh during long exposures to retain DDR3 contents).
- **Native shutter-dial long exposures (`45s..600s`) & `Imager_Power_Manage_Wait_End` 60 s timeout fix**: dialing past 30" in M/S steps through `45s..600s` (`tv_dial_dec_hook` / `tv_dial_inc_hook` / `tv_wid_get_hook` / `tv_osd_str_hook`, encoding `idx << 8` in the LV shutter widget getter so the stock widget dirty-check redraws per click & clearing stale long-exp state whenever dialing down from `tv_idx != 0`). Stock `MechShutterExec` & `DarkShutterExec` put F20 analog circuits into power-save via `Imager_Power_Manage_Start` (OS Alarm #6 -> `FLG 0x3B` bit 1) then wait via `Imager_Power_Manage_Wait_End`, which hardcodes `twai_flg(..., 60000 ms)`. For exposures >= 35 s (`45s..600s` & matching dark-frame NR), `longexp.c` inhibits auto power-save, polls `FLG 0x3B` across `target_ms + 5000 ms`, & supports race-free `[OK]` early shutter close (stops Alarm #6, wakes F20 w/ 50 ms warm-up, stops Timer32 ch 1 under IRQ mask, checks `FLG 0x40 bit 0x1000`, fires `stock_shutter_close_isr`, & patches `meta +0xF70/+0xF48/+0x48` to actual duration); stock <= 30 s exposures delegate untouched to stock `Imager_Power_Manage_Wait_End`
- **Foveon F20 Imager (`0x00..0xFA`, I2C ch 0 `0x2C`, chip ID `reg[0x00] = 0x14`, 40 MHz input oscillator)**:
  - **ISO-invariant still sensor & ISO 50 M5Slave calibration**: `Imager_Set_Ctrl` writes zero ISO-dependent registers in still capture (`modes 1,3,4,5`); all still ISO 50..6400 staging is digital gain inside Spartan-6 FPGA `0x6A..0x6F` (`0xA0178FB0`: ISO 50 `0x01FF`/`0x00FF` = `0.5×`/`0.25×`, ISO 100 `0x03FF`/`0x01FF` = `1×`/`0.5×` up to ISO 6400 `0xFFFF`). Stock M5Slave left ISO 50 (slot 0) untuned across DP1M/DP2M/DP3M: `HN` Highlight Neutralization B2Y alpha ramp (`0x5728B0`/`950`/`9F0[0]`) copy-pasted ISO 100 `(1200,950)` instead of `0.5×` `(600,475)` (causing JPEG yellow highlights when Blue clips below `1200`), `Im_MBch_NR_Frame_Iso_Ctrl` mode-0 (`0x5C5788[0]`) held stray `(6,5)` instead of `(1,1)`, and `Im_SPR_Ctrl` `.data` (`0x0C5DC0` -> `0x80005DC0[0]`) held `[1,1,3,3]` stubs instead of calibrated `[6,6,14,14]` / `[18,9,18,9]` (causing ISO 50 grain/speckle); all three are patched in `m5/mod.rs`. Only LV ISO ≥ 200 adjusts F20 ramp Vref `0xA9..0xAE` (`0x03F8 -> 0x036C`).
  - **Rolling shutter timing (`PCLK = 64 MHz`, `ADC_CLK = 64 MHz` in still / `32 MHz` in LV)**: full-res Rolling (`mode 1, sm=1`) has `ROWT = 4521` (`70.64 µs/row`), full readout **`230.6 ms`**, and hardware 1-row minimum exposure **`1/14,156 s`** (`0x32..0x34`; stock `0xA0001164` already carries Tv up to `1/10,000 s`). Low-res 4× binning (`mode 5`) cuts rolling readout to **`88.3 ms`**. LV `mode 18` (`SRO mode 12`, `1280×408`) halves Y-rows to **`16.4 ms` (~60 fps)**, but stock routes it exclusively through `LV_Frame_Movie` (`0xA0036F94`, `type=2`, movie display/AF/AE path `0xA0166506`) rather than still `LV_Frame_Normal` (`0xA0036CC0`, `type=1`), so still-LV 60 fps remains gated on live hardware probing.
  - **ADC companding & factory ROMs**: `0xAF/0xB0` loads a 33-segment `√2` nonlinear ADC ramp (`0xA07AEE8A` -> CAMF `RMPSData`); `0x78..0x7C` loads 1,024 B `TGMem` microcode (`0xA07AE688`); `0x25..0x2B` reads 64 B OTP `PROMData`; imager temp is a separate 12-bit I2C IC (`0xA001B132`, `0.0625 °C/LSB`).
- **M5Slave Milbeaut HW blocks (`Firm.bin`)**: per-channel R/G/B 1D LUTs (`0x4010D000/E000/F000`), B2Y edge/sharpness (`0x40100800..0E`), **B2Y YNR Luma NR (`0x40100700`, `0x4B28C4`)**, and `Im_SPR` Chroma NR (`0x400A0000`, `0x4E5C42`) are all active via `hook_iq.fr80` (see [isp-pipeline.md](isp-pipeline.md)). **Critical silicon pitfall**: `Im_MBch` (`0x40061000/5000`, `0x4A1A40`) is **Foveon RAW white-balance/sensitivity pre-gain** (NOT Luma NR — modifying its `[+0x0A]` multiplier shifts R:G:B balance and produces green final images). Remaining untapped M5 blocks: `Im_REC` 256 B LUT RAM (`0x4A7F78`) and `Im_X0ch` HW 256-bin Y histogram (`0x49DFB0`).
- **M6M utilized & remaining headroom**: zero-wait-state RWX ITCM (`0x00000400..0x00004000`, `15,360 B`), dead HDMI `Im_HIF` (`11,284 B` data-only cave), `Interval Timer Pro` (`Screen 0x3C`, 1 s floor & `INF` count), `Im_Xch` HW 256-bin Y histogram (`Highlight Protect` in `tools.c`), and `Im_REC0` Mode 7 `Edge_Out` 30 fps HW focus peaking (`draw_peaking_hw` in `hud.c`) are now active. Remaining untapped M6M block: `Im_VLD` / `IM_DISP_SET_WARNING` HW zebra.

The packed mode follows `packed_mode` in `crates/dp2m/src/catalog.rs` (film order defines the on-camera mode ids `9 + index`) & `packed_cm` in `firmware/m6m/ui/ui.c`

---

## 4. Verification

```sh
cargo test --release --workspace
cargo run --release -- verify out
```

The builder also checks protected stock regions, hook sites, payload bounds, & the M5 checksum on every build. Host-side FR80/ARM946 emulators, static analysis, and PBT validate firmware behavior and instruction/bus models; they do not prove sensor timing, cache/DMA behavior, or final image quality on physical cameras. Physical DP2M stopwatch measurements and HIL USB checks are reported separately from emulator evidence
