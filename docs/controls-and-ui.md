# M6M Menus, Persistence, & Custom Controls

Formal reference for the M6M (`C77FRM`/`C78FRM`/`C79FRM`, ARM946E-S big-endian) user interface, custom screens, NOR persistence layout, and hardware control state machines.

See [hardware.md](hardware.md) for memory regions, cave budgets, and hook mechanics.

---

## 1. Menu Architecture & Custom Screens

The main menu expands from 10 to **11 pages** (inserting **Film** as page 2; tab width 52 px) and adds **8 custom screens** (`0x21..0x28`) in the stock dead factory screen vtable slots (`0xA07DEBAC..0xA07DEBC8` on DP2M):

| Screen ID | Title | Entry Point | Contents |
| --- | --- | --- | --- |
| `0x21` | `DOOM` | Setup P4 > DOOM | Standalone `D2AP` SD applet (`DOOM.BIN` at `0xA1CC0000..0xA1E00000`) |
| `0x22` | `Focus Settings` | Shoot P5 > Focus Settings | `AF Limit Mode`, `Focus Ring Control`, `Auto Magnification`, `Focus Peaking Mode`, `MF Distance / DoF`, `AF-S Priority`, `Focus Bracketing` |
| `0x23` | `Live View` | Setup P1 > Live View | `Outer Frame`, `Zebra Pattern Level`, `Zebra Pattern Color`, `Focus Peaking Level`, `Focus Peaking Color`, `Center Mark` |
| `0x24` | `Display & Power` | Setup P2 > Display & Power | Stock LCD/power settings + `Night Vision LV` (`Off`, `+2 EV`, `+4 EV`, `Astro 3fps`) |
| `0x25` | `Lens & Shutter` | Setup P2 > Lens & Shutter | `Vignetting`, `Distortion Correction`, `Shutter Mode`, `Long Exposure NR`, `Lateral CA`, `Auto Horizon`, `Long Exp Timer` |
| `0x26` | `Image Processing` | Setup P2 > Image Processing | `Chroma NR`, `Luma NR`, `Sharpness Mode`, `Highlight Tone`, `Tone & LUT Mode`, `Auto-ETTR / HL`, `B&W Filter` |
| `0x27` | `Focus Bracketing` | Focus Settings > Focus Bracketing | `Start Stack`, `Arm Shutter`, `Step Size`, `Shot Count`, `Direction` |
| `0x28` | `AEL Custom` | Shoot P5 > AEL Button Settings > Custom | `Tap Toggle` (binary toggle), `Hold + Dial` (multi-choice QS/shooting stepper) |

### Key Main-Menu Additions
- **Film Page (Page 2)**: `Print/Darkroom Paper` (context-aware for Color Neg / B&W / SD LUT / DuoTone), `Film Engine` (`HW Fast` / `3D Spectral`), `Film Grain`, `Highlight Diffusion`, `Halation`, `X3 Fill Light`.
- **Shoot Pages**: `Color Mode` at Shoot P2 row 0; `Match LV Mask` under `Grid Segment Display` on Shoot P3; `AEL Button Settings` (`menu 0x23`) gains row 3 (`Custom`) and `Focus Settings` sits on Shoot P5.
- **Setup Pages**: `Live View`, `LCD Wake Delay`, `USB Mode` (`MSC`/`PTP`/`EOS`) on Setup P1; `Extended EXIF`, `Image Processing`, `Lens & Shutter`, `Display & Power` on Setup P2; `Sound Settings` and `Quartz Date` on Setup P3; `Imager Temp`, `Shutter Count`, `AEL Screenshot`, `DOOM` on Setup P4.

---

## 2. AEL "Custom" Button Remap State Machine

Configured via **Shoot P5 > AEL Button Settings > Custom** (`menu 0x23` value `3`, opening `Screen 0x28`). Selecting one of the 3 stock AEL behaviors (`AE Lock`, `AF Lock`, `AF+AE Lock`) preserves 100% stock behavior.

### 2.1 Dual-Action Assignment
- **Tap Toggle (`MENU_AEL_TAP`, default `Shutter Mode`)**: any binary (2-choice) toggle — `Off`, `Shutter Mode`, `Match LV Mask`, `Film Engine`, `Distortion Correction`, `Lateral CA`, `Auto Horizon`, `Long Exposure NR`, `Focus Peaking Mode`, `MF Distance / DoF`, `AF-S Priority`, `Outer Frame`, `LCD Wake Delay`.
- **Hold + Dial (`MENU_AEL_HOLD`, default `ISO Sensitivity`)**: any multi-choice setting — `Off`, all stock QS items (ISO, WB, Flash, Drive, Metering, Quality, Aspect/Size, Color Mode, etc.), plus `Color Effect`, `Paper/LUT/DuoTone`, `Film Grain`, `Halation`, `X3 Fill Light`, `Grid`, `Highlight Diffusion`, `Quartz Date`, `Vignetting`, `Highlight Tone`, `Auto-ETTR / HL`, `B&W Filter`, `Long Exp Timer`, `Night Vision LV`.

### 2.2 Live View Input & Debounce Contract
Implemented in `firmware/m6m/ui.c` (`lv_key_hook` at `M_LV_KEY_SITE`, `ael_idle_poll` via `sw28_guard_hook`, `ael_lv_commit_hook` at `M_LV_COMMIT1_SITE` / `M_LV_COMMIT2_SITE`):

```text
Live View (stock_ael_get() == 3)
  │
  ├─► Key 0x08 (AEL pressed)
  │     ├─ Physical AEL bit M_KEY0[17:16] == 0 (synthetic/instant pulse):
  │     │    fire Tap Toggle immediately
  │     ├─ Hold + Dial == Off:
  │     │    fire Tap Toggle immediately on press (zero release latency)
  │     └─ Hold + Dial != Off:
  │          arm (held = 1, dialed = 0); suppress stock AE/AF lock
  │
  ├─► Key 0x20 / 0x40 (Rear Dial CCW / CW) while M_KEY0[17:16] != 0
  │     └─ set dialed = 1; step Hold + Dial menu (-1 / +1); consume key
  │
  └─► Idle Poll (`ael_idle_poll`) detects M_KEY0[17:16] == 0 while held == 1
        ├─ dialed == 0 -> fire Tap Toggle on release
        └─ dialed == 1 -> clear state (no stray Tap Toggle)
```

### 2.3 OSD0 Status Pill & Cold-Boot Safety
- **Toast Overlay**: every Tap or Hold+Dial step renders `"<Item>: <Value>"` inside an OSD0 pill in the unoccupied top-center band `(x=128..512, y=44..76)` for `1.4 s` (`1400 ms`). Because `SCREEN_LV` redraw messages `(4, 0)` / `(4, 2)` / `(4, 3)` call `stock_osd_clear(0)` before repainting LV widgets, `ael_lv_commit_hook` hooks both `bl stock_osd_commit` sites in `SCREEN_LV` and repaints the active pill immediately prior to commit.
- **Cold-Boot `.bss` Guard**: M6M payload `.bss` (`0xA1C00000+`) is not zeroed at boot (filled with arbitrary RAM bytes on cold power-up). `ael_st` carries a 32-bit magic `AEL_ST_MAGIC` (`0x41455331`, `"AES1"`); `ael_lv_commit_hook` checks `ael_st.magic == AEL_ST_MAGIC && ael_st.toast_on` so uninitialized RAM can never pass an unterminated string into `stock_text`.

---

## 3. NOR Persistence & Custom Slot Boundary (`NOR 0x400..0x597`)

Stock NVRAM occupies `0x000..0x3E3` in NOR bank 0 (`+0x04..+0x13` holds 16 custom bytes inside the stock block). Extended persistent state (`cs`, `0x198` bytes) lives at NOR `0x400..0x597` (`firmware/m6m/custom.c`):

| NOR Offset | Size | Magic | Scope | Contents |
| --- | --- | --- | --- | --- |
| `0x400..0x51B` | `0x11C B` | `"C4C5"` | Per-slot (`F1`/`F2`) | Full `2 × 0x8C B` stock shooting-settings copies for `F1` & `F2` |
| `0x51C..0x573` | `0x58 B` | `"FX06"` | Per-slot (`C1..C3, F1, F2` + backup) | `6 × 14 B`: 13 shooting/film FX bytes (`+0x04..+0x13`) + 1 packed Focus Settings byte (`NV_PEAKCOL[5:2]` \| `NV_PEAKSENS[5:2]`) |
| `0x574..0x587` | `0x14 B` | `"QS04"` | Global | `8 × u16` menu IDs for Quick Set banks `QS3` and `QS4` |
| `0x588..0x58F` | `0x08 B` | `"IQ01"` | Global | 32-bit `iq_pipe` bitfield (`IQ_PIPE_MASK = 0x7FFFFFFF`, bits `[30:0]`) |
| `0x590..0x597` | `0x08 B` | `"AE01"` | Global | `u16 ael_tap` + `u16 ael_hold` (validated against menu tables on boot/reset) |

### Persistence Invariants
1. **Custom Mode Isolation**: switching into/out of `C1..C3` or `F1..F2` swaps shooting settings (`NV_CUR`), the 13 FX bytes, and the 5 Focus Settings bitfields (`Screen 0x22`), while keeping global Live View overlay preferences, Setup preferences, `QS3`/`QS4`, `IQ01`, and `AE01` intact.
2. **Legacy Migration**: `nv_load_copy` transparently migrates older `"FX04"` / `"FX05"` NOR records to `"FX06"`, preserving user `C1..C3`/`F1..F2` and `QS3`/`QS4` settings while initializing new records (`"IQ01"`, `"AE01"`) to validated defaults.
3. **Reset Safety**: factory `Setup > Reset` resets all custom records (`fx_reset`, `qs_ext_def`, `iq_pipe = 0`, `ael_tap = Shutter Mode`, `ael_hold = ISO`) and flushes `0x400..0x597` atomically via `stock_nor_write`.

---

## 4. Specialized Capture Control Flows

- **4-Bank Quick Set (`QS1..QS4`)**: keeps the 4-slot overview visible on open, bank flip, and D-pad navigation; auto-hides the center grid to a borderless right-edge 4-slot guide **only** while turning the dial on live-preview items (`WB`, `Color Mode`, `Contrast/Sharpness/Saturation`, `Grid`, `Paper`, `Color Effect`), restoring after `1.8 s` of dial inactivity.
- **Truly Silent Electronic Shutter**: `Shutter Mode = Electronic` (when flash is inactive) switches capture to `RollingShutter` (`3`) and skips `stock_shutter_close(1)` after readout (`roll_close_hook`), yielding zero mechanical click and `+0` leaf-shutter actuations (closing once only if Long Exposure NR requires a dark frame).
- **Long Exposure Timer (`45 s..600 s`)**: hooks both `Imager_Power_Manage_Wait_End` call sites (fixing stock's hardcoded 60 s `twai_flg` timeout), inhibits auto power-save, renders a lock-free ARGB4444 countdown pill positioned above the opaque OSD0 bar (`[DISP]` toggles visibility), and supports race-free `[OK]` early termination with exact actual-duration EXIF patching.
- **Focus Bracketing (`Screen 0x27`)**: runs on µITRON Task 4 (`FLG 0x43` bit 3) with aperture-scaled step size (`Fine 0.5x`, `Medium 1.0x`, `Wide 1.5x`, or `Fixed 10p`), `3..15` shots, `Far (+)`/`Near (-)`/`Both (+/-)` direction with backlash pre-approach, full pipeline headroom polling, live key/S2 abort, and automatic return to starting focus pulse.
- **Interval Timer Pro (`Screen 0x3C`)**: relaxes the stock 15 s floor to `1 s` when Electronic Shutter or Dark-Frame NR Off is active, unlocks `cnt = 0` (`NN/INF` unlimited shots), and defers triggers if capture/DRAM pipelines are busy.
