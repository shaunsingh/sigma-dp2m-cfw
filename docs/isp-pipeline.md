# M5Slave ("TRUE II") Hardware ISP & Foveon Color Pipeline

Formal end-to-end signal flow, hardware register contracts, and mathematical definitions for the M5Slave (`Firm.bin`, Fujitsu FR80 big-endian @ 132 MHz) still-capture pipeline across DP1M, DP2M, and DP3M.

See [hardware.md](hardware.md) for full memory maps, hook tables, and silicon constraints.

---

## 1. End-to-End Capture Signal Flow

```text
Foveon F20 3-Layer Sensor (12-bit nonlinear companded ADC, 33-segment sqrt(2) ramp)
  │
  ├─► Spartan-6 XC6SLX25 FPGA (`0x6A..0x6F`): Still ISO 50..6400 digital gain
  │     (sensor analog gain is ISO-invariant in still modes 1/3/4/5)
  │
  ├─► 14-bit Linearization (`LinLUTs_RR/GR/BR`, 0..16383)
  │
  ├─► Hardware RAW `SpatialGain` (`0x4E94BA` / `0x546D06` -> `hook_sgain.fr80`)
  │     Circular radial vignette gain in 14-bit linear RAW (`VA_VIG_COEFFS`, Q10)
  │
  ├─► `Im_MBch` RAW WB Pre-Gain (`0x40061000/5000`, `Im_MBch_Start` @ `0x4D562C`)
  │     Hooked at `0x4D6D1E`/`0x4D6D40` (`VA_IQ_MBCH_START`) ONLY to latch
  │     `SCRATCH_IQ_ACTIVE` (`0x80104800`); stock WB pre-gain MUST run untouched.
  │
  ├─► `CCMatrix` (3×3 signed 12-bit Q7, `0x8000CC44`, commit `0x4B1F20`)
  │     Hooked at `0x4D3782` (`hook_matrix.fr80` @ `VA_MATRIX_BODY`):
  │       • `bw_flt == 6` ("Blue (Top)"): direct Q7 `[0, 0, 128]` bypass of `CCMatrix`
  │       • `bw_flt in 1..5` (Wratten #8/#21/#25/#11/#29): `BW_FLT_CMCM_Q10 @ CCMatrix`
  │       • Film / FP / Stock+Strength: `CMCM_Q10 @ CCMatrix` (or mono Q7 for modes 14..18)
  │
  ├─► B2Y 1D Gamma & Per-Channel RGB LUTs (`0x4010C000/D000/E000/F000`, `GMACTL` `0x40100A00`)
  │     Hooked via `hook_mcas.fr80` -> `iq_lut1d_commit` (`VA_IQ_LUT1D_COMMIT`):
  │       • Optional 12-bit linear-light DR200/DR400 shoulder remap (`VA_IQ_DR_IDX`)
  │       • Independent R/G/B 1D LUTs (`GMACTL[15] = 0`) for HW Split, Matte+Split,
  │         0.00 s HW B&W Toners (`151..190`), and 0.00 s HW DuoTone (`225..232`)
  │
  ├─► B2Y 12-Sector `MCAS` (`0x4B2088`, Q10 hue-sector chroma matrix, `hook_mcas.fr80`)
  │
  ├─► B2Y YCC Post-Processing (`0x40100000..0x4010BFFF`)
  │     • **Luma NR (`B2Y_YNR`)**: `Im_B2Y_Ctrl_Ynr` (`0x4B28C4`, hooked `0x497810` ->
  │       `VA_IQ_YNR_HOOK`, MMIO `0x40100700` `YNR_LVL[15:12]` & `YNR_TH[6:0]`)
  │     • **Sharpness / Edge**: `0x4E60B2` -> `VA_IQ_SHARP_HOOK` (MMIO `0x40100800..0E`,
  │       coring LUT `0x40103000`, overshoot LUT `0x40105000`)
  │     • **12-bit Y-Tone LUT**: `0x497966` -> `VA_IQ_TONE_LUT_HOOK` (MMIO `0x4010A000`,
  │       4096 × u16 monotonic curves: Standard / Soft / Filmic / DR200)
  │
  ├─► `Im_SPR` Chroma NR (`0x400A0000`, `Im_SPR_GetProfile` hooked `0x4E5C42` -> `VA_IQ_SPR_HOOK`)
  │
  ├─► `Im_AFN` FREE-Mode Radial & Affine Warp (`0x40160000`, `hook_afn.fr80` @ `VA_AFN_HOOK`)
  │     Optional Distortion Correction (`k1, k2, k3, zoom`), Lateral CA (`s_cb, s_cr`),
  │     and Auto-Horizon roll (`roll_q in -31..+31`, ±5.0°); plane-relative cached descriptors
  │
  ├─► Optional CPU Spatial Pass (`spatial.fr80` @ `0x5D1500`, hooked at `0x4D7222`)
  │     Skips completely (`+0.00 s`) when no SW effect is active; otherwise runs:
  │       • `ycc.fr80` (17×9×9 Q1 Sakamoto 3D LUT in Work SRAM `0x6A019D00..0x6A01C7FF`)
  │       • `scatter.fr80` (80×53 isotropic pyramid Halation / GR HDF + 8×2 SWAR Grain)
  │       • `neg.fr80` (Raw Negative C-41 orange-mask / B&W silver inversion)
  │       • `quartz.fr80` (crop-aware 7-segment amber phosphor date imprint)
  │
  └─► Hardware JPEG Encoder (`0x4D8496` -> `crop_enc`) & Async Preview/Thumb Resizer (`0x4D7DE2`)
        Crops `jcfg` active window on `Match LV Mask`; M6M syncs SOF0 dimensions to EXIF
```

---

## 2. Hardware Luma NR vs. `Im_MBch` (Critical Silicon Distinction)

| Block | MMIO Base | Stock Routine | Actual Silicon Role |
| --- | --- | --- | --- |
| **`B2Y_YNR`** | `0x40100700` | `B2Y_YNR_Setup` (`0x49776A`) → `Im_B2Y_Ctrl_Ynr` (`0x4B28C4`) | **True hardware Y-channel Luma NR.** `r4[0]` = `mode` (`0..8`, packed to `YNR_LVL[15:12]`), `r4[1]` = `thr` (`0..127`, packed to `YNR_TH[6:0]`), `r4[2..8]` = 3 × `u16` spatial weights. |
| **`Im_MBch`** | `0x40061000` / `0x40065000` | `Im_MBch_Start` (`0x4D562C`) / `0x4A1A40` | **Foveon RAW white-balance & channel-sensitivity pre-gain** (pre-CCMatrix). Modifying `Im_MBch` `[+0x0A]` / `0x40061010` breaks R:G:B balance and produces severe green final images. |

`iq_ynr_hook` (`0x00497810` → `VA_IQ_YNR_HOOK` `0x00764300`) operates exclusively on `Im_B2Y_Ctrl_Ynr`'s `ynr_cfg` struct:
- **Standard (`0`)**: stock per-ISO table untouched.
- **Off (`1`)**: `mode = 0`, `thr = 0` (`MMIO[0x40100700] = 0x0000`, matching stock disable `0x4B4398(0, 0)`).
- **Low (`2`)**: `thr >>= 1`; `mode = max(mode - 1, 1)` when `mode > 1`.
- **High (`3`)**: `thr = min(thr + (thr >> 1), 127)`; `mode = min(mode + 1, 8)`.

`iq_mbch_start` (`0x004D6D1E` / `0x004D6D40`) only latches `SCRATCH_JOB_IQ[job_id & 15]` into `SCRATCH_IQ_ACTIVE` (`0x80104800`) and unconditionally tail-jumps to stock `SYM_MBCH_START` (`0x004D562C`).

---

## 3. Hardware B&W Optical Filters & Pure Foveon Top-Layer Monochrome

`B&W Filter` (`Image Processing` row 6, `iq_pipe[30:28]`, IPC `cmd[0x32][6:4]`) runs in hardware inside `hook_matrix.fr80` (`VA_MATRIX_BODY`) with **zero capture-time overhead (`+0.00 s`)**, overriding any active color mode's matrix:

| Value | Label | Mode | Matrix Form |
| --- | --- | --- | --- |
| `0` | `Off` | Pass-through | Active color mode / film matrix untouched |
| `1` | `Yellow #8` | Wratten Q10 left-mul | `[430, 563, 31] / 1024 @ CCMatrix` |
| `2` | `Orange #21` | Wratten Q10 left-mul | `[666, 358, 0] / 1024 @ CCMatrix` |
| `3` | `Red #25` | Wratten Q10 left-mul | `[901, 143, -20] / 1024 @ CCMatrix` |
| `4` | `Green #11` | Wratten Q10 left-mul | `[143, 819, 62] / 1024 @ CCMatrix` |
| `5` | `Deep Red #29` | Wratten Q10 left-mul | `[1147, -61, -62] / 1024 @ CCMatrix` |
| `6` | `Blue (Top)` | **Direct Q7 bypass** | `VA_BW_FLT_TOP_Q7 = [0x0200, 0, 0, 128, 0, 0, 128, 0, 0, 128]` → tail-jump `0x004B1F20` |

### Why `Blue (Top)` Bypasses `CCMatrix`

On the Foveon X3 F20 sensor, the three stacked photodiodes live at increasing silicon depths (Top ≈ 0.2 µm blue/pan-high-SNR, Middle ≈ 0.8 µm green, Bottom ≈ 2.0 µm red). Reconstructing colorimetric RGB requires large negative off-diagonal terms in `CCMatrix` (especially subtracting deep-silicon red/green noise from the top layer), which amplifies high-ISO luminance noise.

- **Wratten filters (`1..5`)** operate in colorimetric linear RGB (`M_filter @ CCMatrix`), where each row sums to `1024` (`0.00 EV` neutral gray shift), reproducing glass contrast filters over white-balanced scene luminance.
- **`Blue (Top)` (`6`)** bypasses `CCMatrix` entirely and commits `VA_BW_FLT_TOP_Q7` (`[0, 0, 128]` in Q7 = `1.0 × Top_Photodiode`) directly to `0x004B1F20`. Because zero deep-layer subtractions occur, every pixel reads purely from the shallowest, highest-quantum-efficiency Foveon photodiode (the "SPP Monochrome / Top-Layer" look) with drastically lower high-ISO noise and classic orthochromatic / blue-sensitive rendering.

On Live View (`firmware/m6m/lv.c`), `lv_cmcm_hook` mirrors all 6 filters in real time via `Im_B2Y_Set_Color_Matrix`: modes `1..5` compute `W_q10 @ stock_lv_cmcm`, while mode `6` writes Q7 `[0, 0, 128]` directly to the LV B2Y matrix (`0` deep-layer contribution).

---

## 4. Hardware IQ Controls & DuoTone Acceleration

### 4.1 `Im_SPR` Chroma NR (`0x004E5C42` → `VA_IQ_SPR_HOOK`)
Intercepts `Im_SPR_GetProfile`'s 14-byte profile copy:
- **Off (`1`)**: zeroes all 14 profile bytes.
- **Low (`2`)**: halves thresholds `b[0..3] >>= 1`, caps `b[4] <= 1`, clears `b[6] = 0`.
- **High (`3`)**: scales `b[0..3] = min(b[0..3] * 3 / 2, 120)`.

### 4.2 B2Y Sharpness Mode (`0x004E60B2` → `VA_IQ_SHARP_HOOK`)
Runs after stock sharpness setup and first restores stock gain from `0x800014A0` (`SYM_SHARP_RESTORE`, preventing sticky-zero state):
- **Off (`1`)**: clears B2Y edge-enable bit 15 in `0x40100800` + shadow `0x80012FF8` and sets positive/negative gains to `(0, 0)`.
- **Anti-Halo (`2`)**: caps positive overshoot gain at `1` (preserving negative detail gain) and clamps overshoot LUT `0x40105000` (`<= 180` low half, `<= 260` high half).
- **Clarity (`3`)**: programs a wide-radius $r = 2$ zero-sum $5 \times 5$ kernel `[+216, -4, -4, -14, -10, -12] << 2` into `0x40100802..0C`, halves coring deadzone `0x40103000`, and caps overshoot `0x40105000 <= 220`.

### 4.3 Highlight Tone (`0x4010A000` & Linear DR200/DR400)
- **Soft (`1`) / Filmic (`2`) / DR200 software (`3`, when `dr_shift == 0`)**: `iq_tone_lut_hook` (`0x00497966`) composes the stock Contrast offset `(stock_lut[i] << 4) - i` onto monotonic 12-bit curves (`VA_IQ_TONE_CURVES`, `0..4095`) written directly to `0x4010A000`.
- **Linear-Light DR200 / DR400 (`dr_shift in {1, 2}`)**: M6M pulls capture exposure down by 1 EV (`DR200`) or 2 EV (`DR400`) when ISO headroom allows, and `iq_lut1d_commit` remaps the 12-bit linear input index through `VA_IQ_DR_IDX` (`4096 × u16`) **before** gamma and RGB LUT composition while bypassing the post-YCC software tone curve to avoid double-compressing highlights.

### 4.4 Per-Channel RGB 1D LUTs & Zero-Cost DuoTone / B&W Toners
Stock firmware sets `GMACTL[15] = 1` (`0x40100A00`) to share a single 1D gamma bank (`ch = 0`). `iq_lut1d_commit` (`VA_IQ_LUT1D_COMMIT`) switches `GMACTL[15] = 0` and programs independent `R`/`G`/`B` 4096-entry hardware LUTs (`0x4010D000`/`0x4010E000`/`0x4010F000`) for:
- **Tone & LUT Mode**: `HW Split` (mode `1`), `Matte` (mode `2`, shared bank), `Matte + Split` (mode `3`).
- **0.00 s Hardware B&W Toners (`151..190`) & DuoTone (`225..232`)**: `VA_IQ_TONER_LUT1D` converts the 256-entry `(dCb, dCr)` toner ramp into exact per-channel `R/G/B` 1D LUTs (honoring Color Effect strength and `Tone & LUT Mode`), so DuoTone and toned B&W shots execute at **pure hardware speed (`+0.00 s` over stock)** whenever software Grain/Halation/HDF/Quartz are Off. If a software spatial pass *is* enabled, `spatial.fr80` skips re-toning in software because the hardware RGB 1D LUT already baked the exact DuoTone/toner curve.

---

## 5. Hardware `Im_AFN` Radial & Affine Warp (Distortion, TCA, Auto-Horizon)

`hook_afn.fr80` (`VA_AFN_HOOK` `0x00762D00`) drives the Milbeaut `Im_AFN` FREE-mode warp engine (`0x40160000`) on planar YCbCr 4:2:2 buffers before `spatial.fr80`:
- **Per-model lens profiles (`AFN2` at `VA_AFN_PROFILE`)**: signed Q30 `[k1, k2, k3, zoom, s_cb, s_cr]` normalized to the active half-diagonal, calibrated individually for DP1M (19 mm f/2.8), DP2M (30 mm f/2.8), and DP3M (50 mm f/2.8 Macro).
- **Modes composed in a single mesh pass**:
  1. **Distortion Correction** (`slot+0x14C[24]`): Brown-Conrady polynomial $r' = r \cdot \mathrm{zoom} \cdot (1 + k_1 r^2 + k_2 r^4 + k_3 r^6)$.
  2. **Lateral CA / TCA** (`slot+0x14C[25]`): independent radial scaling `s_cb`, `s_cr` for the Cb and Cr planes.
  3. **Auto-Horizon** (`slot+0x14C[31:26]`): signed 6-bit `roll_q` (`-31..+31`, `0.161°/step`, up to `±5.0°`) sampled from the MXC6226XC accelerometer (`afn_ext_pack_byte`, pitch-guarded `den >= 24`, deadband `<= 0.16°`), applying a 2-pass crop-free rotation using `VA_AFN_ROT_LUT`.
- **Why Distortion Correction & Lateral CA default to Off (`0`)**: Merrill's fixed prime lenses (especially DP2M 30 mm and DP3M 50 mm) are already optically well-corrected, and enabling `Im_AFN` resamples every pixel through a bilinear mesh (trading slight micro-contrast / sharpness and ~0.3–0.6 s of DMA time for geometric straightening). Keeping them opt-in preserves stock 1:1 Foveon pixel acutance out of the box.

---

## 6. Auto-ETTR / Highlight-Weighted AE (`Im_Xch` Hardware Y Histogram)

Implemented in `firmware/m6m/pillar_d.c`, `Auto-ETTR / HL` (`Image Processing` row 5, `iq_pipe[22:21]`) closes a real-time metering feedback loop directly over the Milbeaut M6M `Im_Xch` hardware 256-bin luminance histogram (`stock_hw_hist_sync`):
- **Measurement**: computes the 99.5th percentile luma bin `p995` from the live 256-bin Y histogram.
- **Target & Deadband**: target `ETTR_TARGET = 240` (`94.1% IRE`), hysteresis deadband `[234, 244]` (`ETTR_DB_LO..ETTR_DB_HI`) to eliminate flicker.
- **Control Law**: proportional integral trim `trim_q16` with gain `200` Q16 EV/bin (loop gain `~0.23` at `Y = 240`, unconditionally stable under the 3-frame LV pipeline latency) and slew cap `0x2800` (`0.156 EV/frame`):
  - **`HL Protect` (`1`)**: clamps `trim_q16 in [0, +3.0 EV]` (pulls exposure down up to `-3.0 EV` to prevent clipping; never lifts exposure above stock metering).
  - **`Auto-ETTR` (`2`)**: clamps `trim_q16 in [-1.5 EV, +3.0 EV]` (pulls down up to `-3.0 EV` to save highlights, or lifts up to `+1.5 EV` on dark/flat scenes to maximize 12-bit Foveon SNR).
- **Injection Point**: adds `trim_q16` to the metered EV returned by `stock_ae_meter_ev`, automatically feeding P/A/S exposure solving, Auto-ISO, and LV preview without disturbing manual mode or user EV compensation.
