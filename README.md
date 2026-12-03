# dp2m-fw

Custom Firmware for Merrill mirrorless series Sigma cameras

<p>
  <sub>Built with</sub>&nbsp;&nbsp;<a href="https://factory.ai"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/factory-lockup-white.svg" /><source media="(prefers-color-scheme: light)" srcset="docs/assets/factory-lockup-black.svg" /><img src="docs/assets/factory-lockup-black.svg" alt="Factory" height="14" align="absmiddle" /></picture></a>
</p>

<img width="1392" height="3264" alt="SDIM0038" src="https://github.com/user-attachments/assets/00054d82-88f5-4dcf-8022-a4368d78b267" />

## Features

<p>
  <img width="4032" height="3024" alt="IMG_2037" src="https://github.com/user-attachments/assets/a5a387a9-3874-4b9b-bfa5-46be07a7cbe6" />
</p>
<p>
  <img width="3760" height="2816" alt="Screenshot 2026-11-29 at 8 06 53 PM" src="https://github.com/user-attachments/assets/cfed0f46-6910-4b4e-a878-1b502882f337" />
</p>

- Full Merrill lineup support: **DP1 Merrill** (`DP1MV104.bin`), **DP2 Merrill** (`DP2MV105.bin`), and **DP3 Merrill** (`DP3MV102.bin`)
- 40 built-in color & film modes (`Color Mode` at top of `Shoot P2`; paper/engine/grain/halation/highlight diffusion/fill in dedicated `Film` tab) + custom Adobe/Resolve 3D LUTs (`D:\LUT1.BIN..LUT8.BIN`, compiled from `.cube`)
  - Film Engine (`HW (Fast)` / `3D Spectral (Slow, Quality)`), 11-row Print/Darkroom Paper (`Auto`, 8 papers, `Flat Scan` paperless positive, `Raw Negative` C-41 orange-mask / B&W silver negative)
  - 5-state Film Grain & Halation (`Off / Auto / Low / Medium / High`), **Highlight Diffusion (GR HDF)** (`Off / 1/8 / 1/4 / 1/2`, color-preserving isotropic optical bloom fused with halation), X3 Fill Light (`Off / +0.5 / +1.0 / -0.5`), and `-1.0..±0.0..+1.0` Color Effect live slider (in `Picture Settings` row 4 & Quick Set)
  - Backported Quattro modes & Sigma fp/BF looks (`Powder Blue`, `Warm Gold`, `709 Look`, and `DuoTone` w/ 8 curated palettes) grouped before `True Mono` / optical filter mono & analog film stocks
- **Quartz Date Back** (`Off / 'YY MM DD / YYYY MM DD / MM DD 'YY / DD MM 'YY`): warm amber 7-segment optical LED bloom imprinted on JPEGs (crop-aware across all aspect ratios; skips X3F & Raw Negative)
- 2x extra Custom exposure modes (`F1`/`F2`), ISO 50 (manual & Auto-ISO lower limit), 5-shot bracketing
- `±5.0 EV` exposure compensation (expanded from `±3.0 EV` in 1/3-EV steps, w/ EXIF & LV OSD support)
- Auto ISO Settings (`Screen 0x3D`, 3 rows): Lower limit, Upper limit, & Min Shutter speed
- Unlocked AF Limit (`Screen 0x1C`) on DP1 Merrill (`0.20m`) & DP2 Merrill (`0.28m`) (native on DP3 Merrill)
- Live-view & 4-Bank Quick Set enhancements
  - **4-bank Quick Set (`QS1` Blue / `QS2` Orange / `QS3` Green / `QS4` Red — 16 customizable slots)** w/ dial-only auto-hide for live-preview items (`WB`, `Color Mode`, `Color Effect`, `Contrast`, `Sharpness`, `Saturation`, `Grid/Aspect`, `Print/Darkroom Paper`), a **borderless** right-edge D-pad guide, `1.8 s` idle auto-restore, automatic v2.0 QS & `FX04`→`FX05` NVRAM migration, & live ARGB Grid/Aspect preview
  - 18 Grid/HUD/Aspect modes (Off, 6 stock grids, 11 HUD/aspect modes): electronic level, aspect masks (`21:9` XPan, `16:9`, `1:1`, `7:6`, `4:3`) w/ corresponding JPEG crops & EXIF dimension sync, focus peaking (configurable color & sensitivity/Auto), zebras (`90%`/`95%`/`100%` IRE & dual Hi+Lo), RGB histogram, & false color (IRE)
- Imager temperature readout, shutter count, & AEL screenshot capture (`Setup page 4`)
- DOOM
- Multi-model WASM Web Studio (`web/index.html`, via `dp2m sim`) supporting DP1M, DP2M, & DP3M

### Menu Map

| Menu Page | Custom / Moved Items |
| --- | --- |
| **Film** (page 2) | Print Paper, Film Engine, Film Grain, Halation, **Highlight Diffusion** (`Off / 1/8 / 1/4 / 1/2`), X3 Fill Light |
| **Shoot P2** (`0x0F`) | **Color Mode** (row 0), White Balance, Image Quality, Image Size, Picture Settings (+ row 4 **Color Effect**), Color Space |
| **Shoot P3** (`0x10`) | ..., **Match LV Mask** |
| **Shoot P4** (`0x11`) | ..., **Peaking Color** |
| **Auto ISO** (`0x3D`) | Lower Limit (down to ISO 50), Upper Limit, **Min Shutter** |
| **Setup P1** (`0x14`) | ..., **Zebra Level**, **Peaking Level** |
| **Setup P2** (`0x15`) | ..., **AEL Button Settings** (moved from Shoot P4), Focus Limit (`0.20m` DP1M / `0.28m` DP2M) |
| **Setup P3** (`0x16`) | ..., **Quartz Date** (`Off / 'YY MM DD / YYYY MM DD / MM DD 'YY / DD MM 'YY`) |
| **Setup P4** (`0x17`) | ..., **Imager Temp**, **Shutter Count**, **AEL Screenshot**, **DOOM** |

<p align="center">
  <img src="docs/screenshots/film-menu.png" alt="Film Menu" width="49%" />
  <img src="docs/screenshots/setup-menu.png" alt="Setup Menu" width="49%" />
</p>

<details>
<summary>Sim/Emu (QS &amp; Live View)</summary>
<p align="center">
  <img src="docs/screenshots/qs-film-strip.png" alt="QS Film Strip" width="49%" />
  <img src="docs/screenshots/lv-xpan-level.png" alt="Live View 21:9 XPan and Level" width="49%" />
  <img src="docs/screenshots/lv-rgb-histogram.png" alt="Live View RGB Histogram" width="49%" />
  <img src="docs/screenshots/lv-peaking-bw.png" alt="Live View Focus Peaking B&amp;W" width="49%" />
  <img src="docs/screenshots/lv-false-color.png" alt="Live View False Color" width="49%" />
</p>
</details>

See `dp2m.example.fnl` for additional configuration

## Requirements

- Rust 1.85 or newer
  - (optional) `wasm32-unknown-unknown` for wasm sim
- LLVM clang & `ld.lld`
- Host C compiler & `make` for `LuaJIT`
- Stock Merrill firmware package: `data/DP2MV105.bin` (vendored for DP2M), or pass a stock `DP1MV104.bin` / `DP3MV102.bin` path to `build`

or `nix develop` if you have nix installed https://docs.determinate.systems/determinate-nix/

## Build

```sh
cp dp2m.example.fnl dp2m.fnl   # optional
cargo run --release -- build                      # DP2M (default from dp2m.example.fnl)
cargo run --release -- build path/to/DP1MV104.bin # DP1M -> out/DP1MV200.bin
cargo run --release -- build path/to/DP3MV102.bin # DP3M -> out/DP3MV200.bin
```

w/o `dp2m.fnl`, the builder uses `dp2m.example.fnl`.

The package name follows `:version` in the configuration. Set `SOURCE_DATE_EPOCH` for a reproducible package date

## Configure

Features, compiled films, etc. are configured through `dp2m.fnl`

e.x. 

```clojure
{:firmware "data/DP2MV105.bin"
 :version  "2.00"
 :m5 {:grain-scale 0.5}
 :m6m {:iso50 true
       :bkt5 true
       :grids {:zebras false}}}
```

Full example is in `dp2m.example.fnl`

As this is a full fennel program you can use it interactively if you so prefer e.x.

```clojure
;; show only negative and B&W films
;; use Kodak 2383 as the "Auto" paper for every negative
;; hide the zebra overlay.
(local keep {:negative true :bw true})

{:firmware "data/DP2MV105.bin"
 :version  "2.00"
 :films (collect [_ f (ipairs dp2m.films)]
          (values f.slug {:enabled (or (. keep f.kind) false)
                          :paper (if (= f.kind :negative) :kodak-2383)}))
 :m6m {:grids {:zebras false}}}
 ```

## Install

1. Copy the matching package (`out/DP1MV200.bin`, `out/DP2MV200.bin`, or `out/DP3MV200.bin`) to the SD card root.
2. On the camera, open **Setup > Firmware Update**.
3. Confirm the update. Do not remove power until both processors have flashed and the camera has restarted.

The updater accepts package versions from stock onward (`1.04+` DP1M, `1.05+` DP2M, `1.02+` DP3M)

`Firm.bin` or `C77FRM.bin` / `C78FRM.bin` / `C79FRM.bin` are single-processor debug updates

To copy firmware and optional DOOM files to a mounted card and verify the copies:

```sh
cargo run --release -- stage --to /path/to/card --wad /path/to/DOOM1.WAD
```

The `:sd` configuration controls which firmware files `stage` copies.

### Recovery

If a firmware update or bad setting prevents normal Live View boot, hold **PLAY** while powering on the camera to boot directly into Playback mode. From there, press **MENU** and open **Setup > Firmware Update** to re-flash a stock or custom package (or **Setup > Reset** to clear NVRAM).

## DOOM

DOOM uses [doomgeneric](https://github.com/ozkl/doomgeneric)

```sh
git clone https://github.com/ozkl/doomgeneric vendor/doomgeneric
cargo run --release -- build-doom
cargo run --release -- stage --to /path/to/card --wad /path/to/DOOM1.WAD
```

You can also pass `--doomgeneric <dir>` or set `DOOMGENERIC_DIR`, Open **Setup page 4 > DOOM**

Applet looks for `DOOM1.WAD`, `DOOM.WAD`, `DOOMU.WAD`, `DOOM2.WAD`, `PLUTONIA.WAD`, `TNT.WAD`, `FREEDOOM1.WAD`, & `FREEDOOM2.WAD`, respectively in that order

<6mb WADs are preloaded & larger WADs streamed, your mileage may vary...

| Control | Action |
| --- | --- |
| Up / Down | Move |
| Left / Right | Turn |
| Command dial | Turn/Cursor |
| Half/full shutter or OK | Fire/Confirm |
| AEL | Use |
| MENU | DOOM menu |
| DISP | Automap |
| MODE | Cycle views |
| QS + Left / Right | Strafe |
| QS + Up / Down | Run; change explorer region |
| QS + dial | Change weapon |
| QS + AEL | Toggle tilt-strafe |
| PLAY | Exit to Live View |

## Development

`cargo run --release -- <command>`

| Command | Use |
| --- | --- |
| `build [pkg.bin] [--boot-trace]` | Build M5 + M6M images & update package (`DP1M`/`DP2M`/`DP3M` auto-detected from package); `--boot-trace` enables opt-in LCD boot-milestone strip |
| `build-doom [--warp]` | Build `DOOM.BIN`; `--warp` starts in E1M1 |
| `verify [out] [--fw <pkg.bin>]` | Run M6M emulator verification suites (`--suite m6m\|custom\|labels`) |
| `verify-m5 <Firm.bin\|out>` | Check and emulate the M5 image |
| `bench [--md <out.md>] [--dp1m\|--dp2m\|--dp3m <pkg.bin>]` | Run static ELF cave audit, ARM9 HUD/UI & FR80 pixel benchmarks, and quality metrics |
| `stage --to <card>` | Copy selected outputs and verify read-back |
| `sim [--from <out>] [--port <port>]` | Launch the multi-model WASM Web Studio (`web/index.html`, DP1M/DP2M/DP3M) |
| `sim-trace [pkg.bin] [--keys ...]` | Run scripted camera steps without a browser (`--ppm`, `--watch-text`) |
| `re [--fw <pkg.bin>] <subcmd>` | Reverse-engineering helpers (`package`, `dis`, `xrefs`, `callers`, `sid`, `strings`, `menus`, `screens`, `icons`, `nvram`, `liveness`, `text`) |
| `x3f <file.X3F>` | Inspect X3F sections and dump CAMF metadata (`--dump`, `--all`) |
| `disasm-fr80 <Firm.bin> <start> <end>` | Disassemble an FR80 virtual-address range |
| `inspect <file>` | Identify a firmware package, image, or applet |
| `lut <in.cube> <LUTn.BIN>` | Compile (or `lut inspect`) a `.cube` 3D LUT for the camera |

```sh
cargo clippy --release --workspace --all-targets -- -D warnings
cargo test --release --workspace
cargo run --release -- verify out
cargo run --release -- verify-m5 out/Firm.bin
cargo run --release -- bench
```

## Credits

- Sigma for the DP2 Merrill firmware & DP2 Quattro colour calibration
- spektrafilm for early film & paper profiles
- [vkdt](https://jo.dreggn.org/vkdt/src/pipe/modules/filmsim/readme.html) for LUT & spectral upsampling reference
- Darrodi, Finlayson, Goodman & Mackiewicz for the [NPL Merrill spectral sensitivity measurements](data/npl_sigma_merrill.json)
- [Kalpanika/x3f](https://github.com/Kalpanika/x3f) for the X3F CAMF decoding reference
- Calvin Rose & contributors for [Fennel](https://fennel-lang.org/); Mike Pall & contributors for [LuaJIT](https://luajit.org/)
- id Software for DOOM & ozkl & contributors for [doomgeneric](https://github.com/ozkl/doomgeneric)

## Disclaimer

While it is incredibly unlikely this will brick your camera, while the software is well-verified, & while in near-zero chance a brick does happen it is entirely recoverable

I take no responsibility for your camera use at your own (slight) risk etc. etc.
