# dp2m-fw

Custom firmware for Merrill series Sigma cameras (DP1M / DP2M / DP3M)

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


- Support for the full Merrill lineup
- 42 built-in color & film modes w/ physically accurate emulation
  - custom Adobe/Resolve 3D LUTs (`D:\LUT1.BIN..LUT8.BIN`, compiled from `.cube`)
  - Print/Darkroom Papers (8 papers, `Flat Scan` paperless positive, `Raw Negative` C-41 orange-mask / B&W silver negative)
  - HW-accelerated authentic spectral processing (Film Grain, Halation, Highlight Diffusion, etc.)
  - Backported Quattro modes, Sigma fp/BF looks, & zero-cost hardware DuoTone
  - Hardware B&W optical filter simulation (Wratten Yellow #8 / Orange #21 / Red #25 / Green #11 / Deep Red #29 + Pure Foveon Top-Layer `Blue (Top)` bypassing `CCMatrix`)
  - Quartz Date Back Sim
- Hardware ISP & Shooting Controls
  - `Image Processing` menu: B2Y Luma NR, `Im_SPR` Chroma NR, B2Y Sharpness (Off / Anti-Halo / Clarity), 12-bit Highlight Tone (`Soft` / `Filmic` / linear `DR200` / `DR400`), per-channel RGB 1D LUTs (`HW Split` / `Matte`), & `Im_Xch` HW-histogram `Auto-ETTR / HL`
  - `Lens & Shutter` menu: truly silent Electronic Shutter, Long Exp Timer (`45s..600s` w/ countdown pill & `[OK]` early close), RAW `SpatialGain` Vignetting, & `Im_AFN` Distortion / Lateral CA / Auto-Horizon
  - In-camera Focus Bracketing (`Screen 0x27`), unlocked Interval Timer Pro (`1s` floor & unlimited `INF`), & `Night Vision LV` (`+2 EV` / `+4 EV` / `Astro 3fps`)
- Live Preview & Focusing enhancements
  - 20 Grid/HUD/Aspect modes w/ XPAN simulation & Center Mark
  - Focus peaking, Linear Focus Ring, Auto Magnification, AF-S Priority, & MF Distance / DoF HUD
  - Zebras, RGB histogram, & False Color
- 2x extra Custom exposure modes (`F1`/`F2`), ISO 50 (manual & Auto-ISO lower limit w/ shutter), 5-shot bracketing
- 2x extra Quick Set banks (`QS3`/`QS4`) w/ Auto-hide for live-preview items
- Custom AEL button remap (`AEL Custom`: one **Tap Toggle** for any binary setting + one **Hold + Dial** for any multi-choice setting, w/ live OSD status pill)
- Revised USB stack
  - Native PTP photo transfer & USB firmware staging
  - Live debug, FPGA/imager, & control bridge
  - Emulated Canon EOS tethering (live view, remote capture, etc.)
- `±5.0 EV` exposure compensation (expanded from `±3.0 EV` in 1/3-EV steps, w/ EXIF & LV OSD support)
- Service Menus (Imager temp readout, real shutter count, & screenshot capture)
- DOOM & Wasm emulator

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

See `dp2m.example.fnl` for additional configuration, and `docs/` for technical documentation:
- [docs/hardware.md](docs/hardware.md) — full hardware, memory map, hook table, & updater reference
- [docs/isp-pipeline.md](docs/isp-pipeline.md) — M5Slave ("TRUE II") hardware ISP, B2Y YNR, Foveon B&W filters, `Im_AFN`, & Auto-ETTR
- [docs/controls-and-ui.md](docs/controls-and-ui.md) — M6M menus, `Screen 0x21..0x28`, AEL Custom state machine, & NOR persistence

## Requirements

- Rust 1.85 or newer
  - (optional) `wasm32-unknown-unknown` for wasm sim
- LLVM clang & `ld.lld`
- Host C compiler & `make` for `LuaJIT`
- Stock Merrill firmware: `data/DP2MV105.bin` (vendored for DP2M), or pass `DP1MV104.bin` / `DP3MV102.bin` to `build`

or `nix develop` if you have nix installed https://docs.determinate.systems/determinate-nix/

## Build

```sh
cp dp2m.example.fnl dp2m.fnl   # optional
cargo run --release -- build                      # DP2M (default)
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

If a bad setting or firmware update prevents Live View boot, hold **PLAY** while powering on to boot straight into Playback, then press **MENU** and open **Setup > Firmware Update** (or **Setup > Reset**).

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
| `build [pkg.bin] [--boot-trace]` | Build both firmware images and the update package (`DP1M`/`DP2M`/`DP3M` auto-detected) |
| `build-doom [--warp]` | Build `DOOM.BIN`; `--warp` starts in E1M1 |
| `verify [out\|Firm.bin]` | Run M6M & M5 firmware checks (`--suite m6m\|custom\|labels\|m5`) |
| `audit [out_dir]` | Static cave budget, top symbols, hooks, stack/ISA, & M5 SRAM audit |
| `bench [--md <out.md>]` | Run ELF cave audit, ARM9/FR80 benchmarks, & quality metrics (`--save`/`--compare`) |
| `cam <subcmd>` | Live USB/PTP camera transfer, inspection, & tethering |
| `stage --to <card>` | Copy selected outputs and verify read-back |
| `sim` | Run the browser simulator |
| `sim-trace` | Run scripted camera steps without a browser |
| `re <subcmd>` | Reverse-engineering helpers (`dis`, `xrefs`, `callers`, `menus`, `nvram`, `liveness`, ...) |
| `x3f <file.X3F>` | Inspect X3F sections and dump CAMF metadata |
| `disasm-fr80 <Firm.bin> <start> <end>` | Disassemble an FR80 virtual-address range |
| `inspect <file>` | Identify a firmware package, image, or applet |
| `lut <in.cube> <LUTn.BIN>` | Compile (or `lut inspect`) a `.cube` LUT for the camera |

```sh
cargo clippy --release --workspace --all-targets -- -D warnings
cargo test --release --workspace
cargo run --release -- verify out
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
