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
  │     Left unhooked so stock WB pre-gain runs untouched; per-job IQ is
  │     latched into `SCRATCH_IQ_ACTIVE` (`0x80104800`) by `iq_hn_stage` (`0x4D6EE0`).
  │
  ├─► `CCMatrix` (3×3 signed 12-bit Q7, `0x8000CC44`, commit `0x4B1F20`)
  │     Hooked at `0x4D3770` (stock `cm=4..8`) and `0x4D3782` (other modes) (`hook_matrix.fr80` @ `VA_MATRIX_BODY`):
  │       • BTOP (`packed 233`): direct Q7 `[0, 0, 128]` bypass of `CCMatrix`
  │       • Film / FP / Stock+Strength: `CMCM_Q10 @ CCMatrix` (or mono Q7 for modes 14..18)
  │
  ├─► B2Y 1D Gamma & Per-Channel RGB LUTs (`0x4010C000/D000/E000/F000`, `GMACTL` `0x40100A00`)
  │     Hooked via `hook_mcas.fr80` -> `iq_lut1d_commit` (`VA_IQ_LUT1D_COMMIT`):
  │       • Optional 12-bit linear-light DR200/DR400 shoulder remap (`VA_IQ_DR_IDX`);
  │         DR100+/DR200+/DR400+ build an output-space shoulder from the live curve (`VA_IQ_DR_FIT`)
  │       • Independent R/G/B 1D LUTs (`GMACTL[15] = 0`) for 0.00 s HW B&W
  │         Toners (`151..190`) and 0.00 s HW DuoTone (`225..232`)
  │
  ├─► B2Y 12-Sector `MCAS` (`0x4B2088`, Q10 hue-sector chroma matrix, `hook_mcas.fr80`)
  │
  ├─► B2Y YCC Post-Processing (`0x40100000..0x4010BFFF`)
  │     • **Luma NR (`B2Y_YNR`)**: `Im_B2Y_Ctrl_Ynr` (`0x4B28C4`, hooked `0x497810` ->
  │       `VA_IQ_YNR_HOOK`, MMIO `0x40100700` `YNR_LVL[15:12]` & `YNR_TH[6:0]`)
  │     • **Sharpness / Edge**: `0x4E60B2` -> `VA_IQ_SHARP_HOOK` (MMIO `0x40100800..0E`,
  │       coring LUT `0x40103000`, overshoot LUT `0x40105000`)
  │     • **Dynamic Range HN shift**: `0x4D6EE0` and HN threshold getters `0x540A70`/`0x540A90`
  │       shift HN alpha thresholds right by `dr_shift` for DR200 (1) / DR400 (2)
  │
  ├─► `Im_SPR` Chroma NR (`0x400A0000`, `Im_SPR_GetProfile` hooked `0x4E5C42` -> `VA_IQ_SPR_HOOK`)
  │
  ├─► `Im_AFN` FREE-Mode Radial & Affine Warp (`0x40160000`, `hook_afn.fr80` @ `VA_AFN_HOOK`)
  │     Optional Distortion Correction (`k1, k2, k3, zoom`) and Auto-Horizon roll
  │     (`roll_q in -31..+31`, ±5.0°); plane-relative cached descriptors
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

`iq_ynr_hook` (`0x00497810` → `VA_IQ_YNR_HOOK` `0x00764400`) operates exclusively on `Im_B2Y_Ctrl_Ynr`'s `ynr_cfg` struct:
- **Standard (`0`)**: stock per-ISO table untouched.
- **Off (`1`)**: `mode = 0`, `thr = 0` (`MMIO[0x40100700] = 0x0000`, matching stock disable `0x4B4398(0, 0)`).
- **Low (`2`)**: `thr >>= 1`; `mode = max(mode - 1, 1)` when `mode > 1`.
- **High (`3`)**: `thr = min(thr + (thr >> 1), 127)`; `mode = min(mode + 1, 8)`.

`Im_MBch` is left unhooked so RAW white balance and channel sensitivity pre-gain stay at stock calibration. Per-job IQ state (`SCRATCH_JOB_IQ[job_id & 15]`) is latched into `SCRATCH_IQ_ACTIVE` (`0x80104800`) at the Highlight Neutralization stage hook `iq_hn_stage` (`0x004D6EE0` → `VA_IQ_HN_STAGE`).

---

## 3. Dynamic Range, Highlight Neutralization & Highlight Protect

`Dynamic Range` uses `iq_cur[0][7:6]` (`0=Off, 1=DR200, 2=DR400, 3=DR100+`) plus the fit flag `iq_cur[1][6]` (menu values `3 = DR100+`, `4 = DR200+`, `5 = DR400+`; the flag is kept only while DR200/DR400 is set) and shifts HN alpha thresholds right by `dr_shift` for both `thr_hi/p2` and `thr_lo/p3`, preserving stock tables at `dr_shift == 0`. The capture-side `cap_ring_get_dr` compensation is selected from ISO headroom (DR200 needs ISO 200, DR400 needs ISO 400; DR200+/DR400+ use the same gain and gating, DR100+ keeps the ISO gain at every ISO) and composes with the 12-bit linear-light shoulder remap in `iq_lut1d_commit` (`VA_IQ_DR_IDX`, 4096 × u16, or `VA_IQ_DR_FIT` for the `+` modes). The `+` modes read three global settings from the `"DR01"` NOR record (`Image Processing` rows `DR+ Knee` `0x188`, `DR+ Shoulder` `0x189`, `DR+ Highlight Limit` `0x18A`), sent per capture in `cmd[0x34]`.

`Highlight Protect` (`iq_cur[1][1]`) closes a metering feedback loop over the M6M `Im_Xch` hardware 256-bin luminance histogram. It targets 94.1% IRE with a hysteresis deadband and clamps exposure trim to prevent highlight clipping; it is separate from the per-shot HN shoulder and is disabled by default.

The older B&W Filter, lateral-TCA, and Soft/Filmic Y-tone controls have been retired. BTOP (`packed 233`) remains a direct Q7 top-layer Foveon monochrome matrix bypass, not a Wratten filter.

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

### 4.3 Dynamic Range (`0x4010C000` & Linear DR200/DR400)
- **Linear-Light DR200 / DR400 (`dr_shift in {1, 2}`)**: M6M pulls capture exposure down by 1 EV (`DR200`) or 2 EV (`DR400`) when ISO headroom allows, and `iq_lut1d_commit` remaps the 12-bit linear input index through `VA_IQ_DR_IDX` (`4096 × u16`) **before** gamma and RGB LUT composition. HN thresholds shift by the same `dr_shift`, so highlight neutralization follows the exposure compensation instead of the retired Soft/Filmic Y-tone curves.
- **DR100+ / DR200+ / DR400+ (`cmd[0x32]` bit 0 → IQ word bit 8, level = `dr_shift` 0/1/2; `cmd[0x34]` → IQ word bits `[15:9]`)**: the classic shoulder runs from the knee (`0.45` / `0.30` of the 12-bit range) to index 4095, but the stock Standard curve (`0x0054CC94`) is already white at index 2700, so most of the shoulder lands on the white plateau: with Standard, DR200 lifts the white point by only `+0.14 EV` and DR400 by `+0.47 EV`. Remapping the input index (the first `+` design) cannot fix that either, because Standard is nearly flat near its top (index 2000 → 250, 2400 → 254), so recovered highlights only spread over output levels 251–255. `iq_dr_fit` (`VA_IQ_DR_FIT` @ `0x00769100`, FR80) therefore builds the 8-bit output per capture from the live curve: `Tv = lut[4095]`, `W` = first index equal to `Tv`, knee `K = (W × kq) >> 10`, input `x = i << level`. Up to `K` the output is `lut[x]`, identical to the classic modes; above it, `out = lut[K] + ((Tv − lut[K]) · g + 2048) >> 12` with `u = (log2 x − log2 K) / (log2 X − log2 K)` (Q16, `log2` from a 4096-entry Q12 table, reciprocal rounded up so `u` reaches exactly 1 at `X`), `X = (4095 << level) · 2^−limit`, and `g = u (1 + c) / (1 + c u)` in Q12. Settings (`"DR01"`, `cmd[0x34]` `[2:0]` knee, `[4:3]` shape, `[6:5]` limit):
  - **DR+ Knee**: `Auto` (`0.50 W` for DR100+, `0.45 W` for DR200+, `0.30 W` for DR400+) or `30%`..`90%` of `W`. A lower knee starts the roll-off in the midtones and keeps more highlight separation; a higher knee keeps more of the stock curve and leaves less room.
  - **DR+ Shoulder**: `Moderate` (`c = 1`, default), `Even` (`c = 0`, linear in `log2`, the flattest top), `Soft` (`c = 3`, brighter highlights, compressed toward the top), `Follow Curve` (the earlier index-space shoulder: `y = K + (d·A + den/2) / den`, `d = x − K`, `A = W − K`, `B = X − K`, `R = ((B − A) << 16) / B`, `den = A + ((d·R) >> 16)`, clamped monotonic and `≤ W`, output `lut[y]`, so it keeps the curve's own shape).
  - **DR+ Highlight Limit**: `0`, `-0.25`, `-0.5`, `-1.0 EV` moves `X` below the 12-bit top, so the white level is reached earlier (use it when the sensor clips below index 4095, or for brighter highlights).
  With Standard and default settings, DR100+ maps the old white point (index 2700) to 250 and reaches 255 at 3880 (the index-space shoulder gave 253 and 4091). For DR200+/DR400+, gain, ISO gating, and HN shift match the classic modes. DR100+ (`dr_shift` 0 with the fit flag, latched as `4`) keeps the ISO gain and HN thresholds, so it has no ISO gating; whether the sensor reaches past `W` at ISO 100/50 is not yet measured. Tables live at `VA_IQ_DR_TBL` (`0x00769400`: knee Q10, limit `log2` Q12 and `2^−x` Q10, shape `c`) and `VA_IQ_LOG2` (`0x00769440`, `4096 × u16`). The generator uses a 32-step software divide per shoulder index (at most about 1.4 M FR80 steps per capture; `Even` skips it); `build_iq_dr_fit_lut` in `m5/mod.rs` is the bit-exact reference.

### 4.4 Per-Channel RGB 1D LUTs & Zero-Cost DuoTone / B&W Toners
Stock firmware sets `GMACTL[15] = 1` (`0x40100A00`) to share a single 1D gamma bank (`ch = 0`). `iq_lut1d_commit` (`VA_IQ_LUT1D_COMMIT`) switches `GMACTL[15] = 0` and programs independent `R`/`G`/`B` 4096-entry hardware LUTs (`0x4010D000`/`0x4010E000`/`0x4010F000`) for:
- **B&W silver black point (`151..190`)**: the pack's B&W tone LUTs encode each paper's Dmax as a raised floor (Tri-X 400 Neutral Fiber starts at sRGB code `29`, HP5 Plus at `47`). With `:m5 {:bw-black-point :display}` (default) the builder applies black-point compensation in the sRGB-encoded domain, $p' = (p - p_0) / (p_1 - p_0)$ with $p_0 = \mathrm{lut}[0]$ and $p_1 = \mathrm{lut}[4095]$, so paper black lands on code `0` (Tri-X: `lut[20]` `62 -> 37`, `lut[368]` `180 -> 170`). The AdobeRGB LUT is re-encoded from the same compensated luminance, and the M6M LV 18-knot looks use the same sRGB LUT, so the LV black knot matches the capture. `:print` keeps the pack LUTs unchanged (paper Dmax floor).
- **0.00 s Hardware B&W Toners (`151..190`) & DuoTone (`225..232`)**: `VA_IQ_TONER_LUT1D` converts the 256-entry `(dCb, dCr)` toner ramp into exact per-channel `R/G/B` 1D LUTs (honoring Color Effect strength), so DuoTone and toned B&W shots execute at **pure hardware speed (`+0.00 s` over stock)** whenever software Grain/Halation/HDF/Quartz are Off. If a software spatial pass *is* enabled, `spatial.fr80` skips re-toning in software because the hardware RGB 1D LUT already baked the exact DuoTone/toner curve.

---

## 5. Hardware `Im_AFN` Radial & Affine Warp (Distortion, Auto-Horizon)

`hook_afn.fr80` (`VA_AFN_HOOK` `0x00762D00`) drives the Milbeaut `Im_AFN` FREE-mode warp engine (`0x40160000`) on planar YCbCr 4:2:2 buffers before `spatial.fr80`:
- **Per-model lens profiles (`AFN2` at `VA_AFN_PROFILE`)**: signed Q30 `[k1, k2, k3, zoom, s_cb, s_cr]` normalized to the active half-diagonal, calibrated individually for DP1M (19 mm f/2.8), DP2M (30 mm f/2.8), and DP3M (50 mm f/2.8 Macro).
- **Modes composed in a single mesh pass**:
  1. **Distortion Correction** (`slot+0x14C[24]`): Brown-Conrady polynomial $r' = r \cdot \mathrm{zoom} \cdot (1 + k_1 r^2 + k_2 r^4 + k_3 r^6)$.
  2. **Auto-Horizon** (`cmd[0x33][5:0]` → `slot+0x14C[31:26]`): signed 6-bit `roll_q` (`-31..+31`, `0.161°/step`, up to `±5.0°`) sampled from the MXC6226XC accelerometer (`auto_horizon_sample_roll_q`, pitch-guarded `den >= 24`, deadband `<= 0.16°`), applying a 2-pass crop-free rotation using `VA_AFN_ROT_LUT`.
- **Defaults**: Distortion Correction (`NV_EXIF_META` bit 2: `0 = Off`, `1 = On`) is Off by default. Auto-Horizon and manual SpatialGain vignette remain Off by default; positive SpatialGain lift is capped at common three-channel corner-saturation headroom.

---

## 6. Highlight Protect (`Im_Xch` Hardware Y Histogram)

Implemented in `firmware/m6m/shoot_tools.c`, `Highlight Protect` (`iq_cur[1][1]`) closes a real-time metering feedback loop directly over the Milbeaut M6M `Im_Xch` hardware 256-bin luminance histogram (`stock_hw_hist_sync`):
- **Measurement**: computes the 99.5th percentile luma bin `p995` from the live 256-bin Y histogram.
- **Target & Deadband**: target `ETTR_TARGET = 240` (`94.1% IRE`), hysteresis deadband `[234, 244]` (`ETTR_DB_LO..ETTR_DB_HI`) to eliminate flicker.
- **Control Law**: proportional integral trim `trim_q16` with gain `200` Q16 EV/bin (loop gain `~0.23` at `Y = 240`, unconditionally stable under the 3-frame LV pipeline latency) and slew cap `0x2800` (`0.156 EV/frame`):
  - **On (`1`)**: clamps `trim_q16 in [0, +3.0 EV]` (pulls exposure down up to `-3.0 EV` to prevent clipping; never lifts exposure above stock metering). Off (`0`) bypasses the trim.
- **Injection Point**: adds `trim_q16` to the metered EV returned by `stock_ae_meter_ev`, automatically feeding P/A/S exposure solving, Auto-ISO, and LV preview without disturbing manual mode or user EV compensation. Host-side histogram/emulator checks validate this control law; actual sensor highlight behavior still requires physical-camera confirmation.
