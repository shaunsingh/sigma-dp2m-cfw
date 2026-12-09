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
- 40+ built-in color & film modes w/ physically accurate emulation
  - Custom Adobe/Resolve 3D LUTs (`D:\LUT1.BIN..LUT8.BIN`, compiled from `.cube` with `dp2m lut`, or on the camera from **Setup page 4 > Other Settings > Import .cube LUT**)
  - Print/Darkroom Papers + `Flat Scan` & `Raw Negative`
  - HW-accelerated authentic spectral processing (Film Grain, Halation, Highlight Diffusion, etc.)
  - Backported Quattro & Sigma fp/BF modes, DuoTone, etc.
  - Quartz Date Back Sim
  - Favorite color modes: mark them in **Setup page 1 > Color Modes** (On / Favorite / Off). They lead the Color Mode menu, and the QS & AEL Hold + Dial cycle only them. Reorder or remove them in **Setup page 4 > Other Settings > Favorite Color Modes**
- Live Preview & Focusing enhancements
  - 20 Grid/HUD/Aspect modes (XPan, zebras, RGB histogram, false color, etc.) & "Night Vision"
  - Focus peaking, linear focusing, auto magnification, & MF distance / DoF HUD
- Hardware ISP & shooting controls
  - Luma/Chroma NR, sharpness, Dynamic Range (`DR200`/`DR400`, plus `DR100+`/`DR200+`/`DR400+`: a highlight shoulder rolled off in output space from a knee on the tone curve to its white level, with adjustable `DR+ Knee`, `DR+ Shoulder` and `DR+ Highlight Limit`; `DR100+` keeps the ISO gain), & Highlight Protect
  - Distortion correction, vignetting, & auto-horizon
  - Electronic shutter (up to `1/8000s`), long(er) exposures, focus bracketing, interval timer
- 2x extra Custom exposure modes (`F1`/`F2`), ISO 50
- 2x extra Quick Set modes w/ Auto-hide for live-preview items
  - 12 extra assignable QS items: Color Effect, Paper, Film Engine, Film Grain, Halation, X3 Fill Light, Grid, LV Mask, Highlight Diffusion, Quartz Date, Shutter Mode, & Dynamic Range
- Simplified Chinese menus when the camera language is set to 简体中文
  - QS draws a `<item>: <value>` caption for the focused slot; place it in **Setup page 4 > Other Settings > QS Caption** (Below Cross / Lower Left / Upper Left)
  - Other languages show the added menus in English, & stock labels a language leaves blank fall back to English
- Revised USB stack
  - Native PTP photo transfer
  - Live debug/flash & control bridge
  - Emulated Canon EOS tethering (live view, remote capture, etc.)
- `±5.0 EV` exposure compensation (expanded from `±3.0 EV` in 1/3-EV steps, w/ EXIF & LV OSD support)
- Service Menus (Imager temp readout, real shutter count, & screenshot capture)
- DOOM
- Wasm emulator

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

See [docs/settings.md](docs/settings.md) for every added setting on the camera (English / 简体中文), `dp2m.example.fnl` for configuration, and [docs/hardware.md](docs/hardware.md) ([ISP pipeline](docs/isp-pipeline.md)) for internals.

## Requirements

If you want prebuilt binaries you can find them at https://github.com/shaunsingh/sigma-dp2m-cfw/releases & skip to Install

These are builds w/ all features enabled

Else:
- Rust (pinned in `rust-toolchain.toml`; rustup installs it on first `cargo` run)
  - includes the `wasm32-unknown-unknown` target for the wasm sim
- LLVM clang & `ld.lld` 21 (other versions build & verify, but only 21 reproduces the release bytes; `build` warns otherwise)
- Host C compiler & `make` for `LuaJIT`
- Stock Merrill firmware: `data/DP2MV105.bin` (vendored for DP2M), or pass `DP1MV104.bin` / `DP3MV102.bin` to `build`

or `nix develop` if you have nix installed https://docs.determinate.systems/determinate-nix/

### Build

```sh
cp dp2m.example.fnl dp2m.fnl   # optional
cargo run --release -- build                      # DP2M (default)
cargo run --release -- build path/to/DP1MV104.bin # DP1M -> out/DP1MV200.bin
cargo run --release -- build path/to/DP3MV102.bin # DP3M -> out/DP3MV200.bin
```

w/o `dp2m.fnl`, the builder uses `dp2m.example.fnl`.

The package name follows `:version` in the configuration. Set `SOURCE_DATE_EPOCH` for a reproducible package date

### Configure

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

1. Copy `DP1MV200.bin` / `DP2MV200.bin` / `DP3MV200.bin` to the SD card root
2. **Setup > Firmware Update**, confirm, & don't pull power until both processors finish flashing & the camera reboots

(this may take a while! don't fret!)

Accepts any version from stock onward (`1.04+` DP1M, `1.05+` DP2M, `1.02+` DP3M). `Firm.bin` & `C77FRM.bin`/`C78FRM.bin`/`C79FRM.bin` are single-CPU debug images

(Or stage & verify straight to a mounted SD card (controlled by `:sd` in `dp2m.fnl`):)

```sh
cargo run --release -- stage --to /path/to/card --wad /path/to/DOOM1.WAD
```

### Recovery

Hold **PLAY** while powering on to boot straight into Playback, then **MENU > Setup > Firmware Update** (or **Setup > Reset**).

## DOOM

Uses [doomgeneric](https://github.com/ozkl/doomgeneric). Pass `--doomgeneric <dir>` or set `DOOMGENERIC_DIR` if cloned elsewhere. Launch from **Setup page 4 > Other Settings > DOOM**.

```sh
git clone https://github.com/ozkl/doomgeneric vendor/doomgeneric
cargo run --release -- build-doom
cargo run --release -- stage --to /path/to/card --wad /path/to/DOOM1.WAD
```

Looks for `DOOM1.WAD`, `DOOM.WAD`, `DOOMU.WAD`, `DOOM2.WAD`, `PLUTONIA.WAD`, `TNT.WAD`, `FREEDOOM1.WAD`, `FREEDOOM2.WAD` in that order. <6mb WADs preload into RAM, larger ones stream (YMMV).

| Control | Action |
| --- | --- |
| Up / Down | Move |
| Left / Right | Turn |
| Command dial | Turn / Cursor |
| Half/full shutter or OK | Fire / Confirm |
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
| `build [pkg.bin] [--boot-trace]` | Build M5 + M6M images & updater package (`DP1M`/`DP2M`/`DP3M` auto-detected) |
| `build-doom [--warp]` | Build `DOOM.BIN` (`--warp` starts in E1M1) |
| `verify [out\|Firm.bin]` | Run M6M & M5 checks (`--suite m6m\|custom\|labels\|m5`) |
| `audit [out_dir]` | Static cave budgets, top symbols, hooks, stack/ISA, & M5 SRAM audit |
| `bench [--md <out.md>]` | Cave audit, ARM9/FR80 benchmarks, & quality metrics (`--save`/`--compare`) |
| `cam <subcmd>` | Live USB/PTP transfer, inspection, & EOS tethering |
| `stage --to <card>` | Copy outputs to SD card & verify read-back |
| `sim` | Run the browser simulator |
| `sim-trace` | Run scripted camera steps without a browser |
| `re <subcmd>` | Reverse-engineering helpers (`dis`, `xrefs`, `callers`, `menus`, `nvram`, `liveness`, ...) |
| `x3f <file.X3F>` | Inspect X3F sections & dump CAMF metadata |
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
