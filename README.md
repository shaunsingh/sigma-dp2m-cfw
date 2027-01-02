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
- 40+ built-in color & film modes
  - Custom Adobe/Resolve 3D LUTs (`LUT1.BIN..LUT8.BIN` on the SD root, from `.cube`)
  - Kodak/Fuji/etc. Film Sims
  - Favorite modes & adjust filter strength 
  - Print/Darkroom Papers + `Flat Scan` & `Raw Negative`
  - HW-accelerated authentic spectral processing (Film Grain, Halation, Highlight Diffusion, etc.)
  - Backported Quattro & Sigma fp/BF modes, True Mono (top-layer Foveon), DuoTone, etc.
  - Quartz Date Back Sim
- Live Preview & Focusing enhancements
  - Composable Live View overlays (framing grids, aspect masks, electronic level, zebras, RGB histogram, false color, luma waveform) & "Night Vision"
  - HW-accelerated focus peaking, linear focusing, auto magnification, & MF distance / DoF HUD
- Hardware ISP & shooting controls
  - Luma/Chroma NR, sharpness, Dynamic Range (`DR200`/`DR400` & `DR100+`/`DR200+`/`DR400+` w/ adjustable knee, shoulder & highlight limit), & Highlight Protect
  - Distortion correction, vignette compensation, & auto-horizon
  - Electronic shutter (up to `1/8000s`), long(er) exposures (w/ opt-in Cached dark-frame NR), focus bracketing, interval timer
- 2x extra Custom exposure modes (`F1`/`F2`), ISO 50
- 2x extra Quick Set modes w/ Auto-hide for live-preview items
- Revised USB stack
  - Emulated Canon EOS tethering (default `EOS` mode identifies as "Canon EOS 5D Mark II" so standard EOS live view, remote capture, & `dp2m cam` work out of the box)
  - Native PTP photo transfer (switch to `PTP` for native iOS/macOS import w/o EOS emulation, or `MSC` for regular USB mass-storage SD access)
  - Live debug/flash & control bridge
- `±5.0 EV` exposure compensation (expanded from `±3.0 EV` in 1/3-EV steps, w/ EXIF & LV OSD support)
- Service Menus (Imager temp readout, real shutter count, & screenshot capture) & Simplified Chinese UI (QS caption under the cross or in a corner)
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

See `dp2m.example.fnl` for build configuration and [docs/usage.md](docs/usage.md) for further documentation

User's manual (unofficial, covers V1.0 & later nightly builds): [PDF](docs/DP%20Merrill%20CFW%201.00%20Manual.pdf) / [EPUB](docs/DP%20Merrill%20CFW%201.00%20Manual.epub)

## Requirements

If you want prebuilt binaries you can find them at https://github.com/shaunsingh/sigma-dp2m-cfw/releases & skip to Install

These are builds w/ all features enabled

Else:
- Rust 1.88 or newer
  - (optional) `wasm32-unknown-unknown` for wasm sim
- LLVM clang & `ld.lld`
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
       :grids {:diagonal false}}}
```

Full example is in `dp2m.example.fnl`

As this is a full fennel program you can use it interactively if you so prefer e.x.

```clojure
;; show only negative and B&W films
;; use Kodak 2383 as the "Auto" paper for every negative
;; hide the diagonal grid overlay.
(local keep {:negative true :bw true})

{:firmware "data/DP2MV105.bin"
 :version  "2.00"
 :films (collect [_ f (ipairs dp2m.films)]
          (values f.slug {:enabled (or (. keep f.kind) false)
                          :paper (if (= f.kind :negative) :kodak-2383)}))
 :m6m {:grids {:diagonal false}}}
```

## Install

Two ways to get it on the camera the 1st time, pick one. Updates later on go the 2nd way or [from DOOM](#updates-from-doom-optional)

### First install from stock (optional, recommended)

Stock's updater erases the whole flash of the M5 (the camera's 2nd CPU) before it writes it again. If the power goes in between, the M5 is dead & no update from the card gets it back. This way a small rescue program goes in first & does the rest, so a cut can be picked up where it was. A few more steps, but only 1-2 s w/o a way back for the M5 instead of minutes

Done once so far, on a DP1M w/ the battery pulled halfway through on purpose. **DP2M & DP3M: emulator only**, nobody has done it on a camera yet

You need the build requirements above & a package: your own (w/ `:doom true`, the default), or `nightly-20261231-0136` or newer from the releases (older ones get refused)

```sh
cargo run --release -- installer DP1MV200.bin --out out/first   # -> C77FRM.bin & DOOM.BIN (DP2M: C78FRM.bin, DP3M: C79FRM.bin)
```

1. Start from the last stock firmware (`1.04` DP1M, `1.05` DP2M, `1.02` DP3M), w/ a full battery, `Auto Power Off` off & USB out. Copy both files to the SD card root, w/ no other update file (`DPxMVxxx.bin` / `Firm.bin`) on there
2. **Setup > Firmware Update**. It has to say `M6M Only Debug Write.`, anything else: cancel & check the card. Confirm & leave it alone, the camera restarts into live view by itself. The shutter is locked from here to the end, that's how it should be
3. Switch it off, delete `C77FRM.bin` / `C78FRM.bin` / `C79FRM.bin` from the card & switch it on again
4. **Setup page 4 > DOOM** says `M5 INSTALLER` now. Press **OK** & leave it alone for a few min until it says `DONE`. **`2/4 START ADDRESS` is the one moment w/o a way back**, 1-2 s, so really don't pull the battery there
5. Switch the camera off & on, take a photo & delete `DOOM.BIN` (or put the game there)

Did it get cut in step 4? Fresh battery, switch it on & open **Setup > DOOM** again, it goes on where it was. No photos before it says `DONE`. Step 2 is like any other update, a cut in there needs [recovery.md](docs/recovery.md)

### Updates, or a first install w/ stock's updater

1. Copy `DP1MV200.bin` / `DP2MV200.bin` / `DP3MV200.bin` to the SD card root (release V1.0 is firmware 1.00; the package file is named `V200` and the update screen shows 2.00, because the package version has to be at or above the stock firmware)
2. Charge the battery fully & keep only this one update file on the card (no `Firm.bin` / `C7xFRM.bin`)
3. **Setup > Firmware Update**, confirm, & leave it alone until the camera turns itself off. **Don't pull the battery on "Now loading... 2/2"**; still there after 20 min? see [recovery.md](docs/recovery.md)

(this may take a while! 2/2 took ~2.5 min on a DP1M & ~10 min on another camera. don't fret!)

If it says "Firmware update has failed." w/ `0002` or `0006`, wait another 10 min before you remove the battery. The other codes are in [hardware.md](docs/hardware.md#1-firmware-package--updater)

Accepts any version from stock onward (`1.04+` DP1M, `1.05+` DP2M, `1.02+` DP3M). `Firm.bin` & `C77FRM.bin`/`C78FRM.bin`/`C79FRM.bin` are single-CPU debug images

Settings aren't migrated between builds, so after upgrading from an older build do a **full** reset:

1. **Setup > Camera reset**
2. press **AEL** & check the prompt now reads *Reset all camera settings to factory defaults?*
3. **Yes**

Without AEL, Camera reset only restores the stock capture settings (blue tab) & keeps every dp2m setting (Film, Quick Set, Color Modes, overlays, DR+, Pocket Lock, ...). Either way date/time & the imported `LUTn.BIN` files on the card are kept; the full reset also sets the language back to English. Safe Mode (see Recovery) clears the dp2m settings too but leaves most stock ones alone

(Or stage & verify straight to a mounted SD card (controlled by `:sd` in `dp2m.fnl`):)

```sh
cargo run --release -- stage --to /path/to/card --wad /path/to/DOOM1.WAD
```

### Updates from DOOM (optional)

Same 2 files as for the [first install](#first-install-from-stock-optional-recommended), but both of them in one go, w/o stock's `2/2`. The M5's part goes in first, only what's different & w/ the rescue program as a way back. Then stock's updater does the rest: the camera has room for 3 copies of that & this one doesn't go over the one it's running from. So a cut can be made good except for an instant at the very end

Done once so far, on a DP1M, nobody has pulled the battery in the 2nd part yet. **DP2M & DP3M: emulator only.** The camera has to run `nightly-20261231-0136` or newer already (w/ `:doom true`)

1. `cargo run --release -- installer DP1MV200.bin --out out/update` -> `C77FRM.bin` & `DOOM.BIN` (DP2M: `C78FRM.bin`, DP3M: `C79FRM.bin`)
2. Full battery, `Auto Power Off` off, USB out. Copy both files to the SD card root, no other update file on there
3. **Setup page 4 > DOOM**, not Firmware Update. It lists 2 parts, press **OK** & wait for `THE M5 IS DONE`
4. It should say `THE CAMERA STARTS FROM COPY 1, THIS GOES TO 2` (or 2 & 3, 3 & 1). **OK**, & leave it alone until the camera has restarted by itself. (stock's page says it turns off after `1/2`, don't mind that)
5. Delete both files from the card

If it says `CAN'T TELL WHICH COPY` in step 4 it still works, but a cut is as bad as in any other update then

Did it get cut? Fresh battery, switch it on & open **Setup > DOOM** again. If the M5's core has changed the camera checks it at every start from then on, more in [usage.md](docs/usage.md#usb--cli) (`m5 arm`)

Settings: see above, same as w/ stock's updater

### Recovery

- **Safe Mode**: hold **MENU** + **DISP** while powering on. The green LED blinks 3 times & the camera boots w/ every dp2m setting at default (Pocket Lock off, USB Mode EOS, mechanical shutter) plus P, Standard, 0 EV, bracketing & grid off, & stock Quick Set. Language, date/time & the other stock settings are kept. It's saved at the next normal power-off, so if the camera dies before that, hold the keys again
- Hold **PLAY** while powering on to boot straight into Playback, then **MENU > Setup > Firmware Update** (or the full **Camera reset** w/ **AEL** above)
- Pocket Lock: 2 quick green blinks then power-off means it's locked. Hold **AEL** while powering on (Safe Mode, PLAY, **QS** + **MODE** & **MENU** + **RIGHT** also get past it)
- Menus won't come up at all: copy `C77FRM.bin` / `C78FRM.bin` / `C79FRM.bin` (DP1M / DP2M / DP3M, from a known-good build's output) to the card root & hold **QS** + **MODE** while powering on. That's Sigma's own M6M emergency flasher, run before any dp2m UI code. That boot skips the dp2m settings, so w/o a flash file the camera comes up on dp2m defaults & saves them at the next power-off. More in [docs/recovery.md](docs/recovery.md)

## DOOM

Uses [doomgeneric](https://github.com/ozkl/doomgeneric). Pass `--doomgeneric <dir>` or set `DOOMGENERIC_DIR` if cloned elsewhere. Launch from **Setup page 4 > DOOM**.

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
| `build [pkg.bin]` | Build M5 + M6M images & updater package (`DP1M`/`DP2M`/`DP3M` auto-detected) |
| `build-doom [--warp]` | Build `DOOM.BIN` (`--warp` starts in E1M1) |
| `installer <pkg.bin> --out <dir>` | `DOOM.BIN` + `C7xFRM.bin`, for a [1st install](#first-install-from-stock-optional-recommended) that keeps the M5 startable & for [updates from DOOM](#updates-from-doom-optional) |
| `rescue applet\|image` | Dump a camera's calibration to SD & build its M5 NOR image ([recovery.md](docs/recovery.md)) |
| `verify [out\|Firm.bin]` | Run M6M & M5 checks (`--suite m6m\|custom\|labels\|m5`) |
| `audit [out_dir]` | Static cave budgets, top symbols, hooks, stack/ISA, & M5 SRAM audit |
| `bench [--md <out.md>]` | Cave audit, ARM9/FR80 benchmarks, & quality metrics |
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
- Darrodi, Finlayson, Goodman & Mackiewicz for the [NPL Merrill spectral sensitivity measurements](data/merrill-npl.json)
- [Kalpanika/x3f](https://github.com/Kalpanika/x3f) for the X3F CAMF decoding reference
- Calvin Rose & contributors for [Fennel](https://fennel-lang.org/); Mike Pall & contributors for [LuaJIT](https://luajit.org/)
- id Software for DOOM & ozkl & contributors for [doomgeneric](https://github.com/ozkl/doomgeneric)

## Disclaimer

While it is incredibly unlikely this will brick your camera, while the software is well-verified, & while in near-zero chance a brick does happen it is entirely recoverable

I take no responsibility for your camera use at your own (slight) risk etc. etc.
