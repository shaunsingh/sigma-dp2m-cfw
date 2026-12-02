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

- Custom Adobe/Resolve derived 3D LUTs (`D:\LUT1.BIN..LUT8.BIN`, compiled from `.cube`)
- Physically accurate film simulation (dedicated `Film` menu tab)
  - HW-accelerated LUTs + 3D spectral processing, print paper sim, grain, halation, & X3 Fill Light
- Backported Quattro colour modes & features, plus layer-direct monochrome optical filters
- 2x extra Custom exposure modes (`F1`/`F2`), ISO 50 (manual & Auto-ISO lower limit), 5-shot bracketing
- `±5.0 EV` exposure compensation (expanded from `±3.0 EV` in 1/3-EV steps, w/ EXIF & LV OSD support)
- min shutter speed for Auto ISO
- live-view enhancements
  - level, additional grids, & aspect masks (`21:9` XPan, `16:9`, `1:1`, `7:6`, `4:3`) w/ corresponding crops & EXIF dimension sync
  - focus peaking (configurable color & sensitivity/Auto), zebras (90%/95%/100% IRE & dual Hi+Lo), RGB histogram, false colour
- Imager temperature readout
- DOOM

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
- V1.05 current firmware (vendored under `data/DP2MV105.bin`)

or `nix develop` if you have nix installed https://docs.determinate.systems/determinate-nix/

## Build

```sh
cp dp2m.example.fnl dp2m.fnl   # optional
cargo run --release -- build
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

1. Copy `out/DP2MV200.bin` to the SD card root.
2. On the camera, open **Setup > Firmware Update**.
3. Confirm the update. Do not remove power until both processors have flashed and the camera has restarted.

The updater accepts package versions from 1.05 onward

`Firm.bin` or `C78FRM.bin` are single-processor debug updates

To copy firmware and optional DOOM files to a mounted card and verify the copies:

```sh
cargo run --release -- stage --to /path/to/card --wad /path/to/DOOM1.WAD
```

The `:sd` configuration controls which firmware files `stage` copies.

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
| `build` | Build both firmware images and the update package |
| `build-doom [--warp]` | Build `DOOM.BIN`; `--warp` starts in E1M1 |
| `verify [out]` | Run M6M firmware checks |
| `verify-m5 <Firm.bin\|out>` | Check and emulate the M5 image |
| `stage --to <card>` | Copy selected outputs and verify read-back |
| `sim` | Run the browser simulator |
| `sim-trace` | Run scripted camera steps without a browser |
| `inspect <file>` | Identify a firmware package, image, or applet |
| `lut <in.cube> <LUTn.BIN>` | Compile a `.cube` LUT for the camera |

```sh
cargo clippy --release --workspace --all-targets -- -D warnings
cargo test --release --workspace
cargo run --release -- verify out
cargo run --release -- verify-m5 out/Firm.bin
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
