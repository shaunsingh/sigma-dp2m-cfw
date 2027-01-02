# Usage

User's manual (unofficial, covers V1.0 & later nightly builds): [PDF](DP%20Merrill%20CFW%201.00%20Manual.pdf) / [EPUB](DP%20Merrill%20CFW%201.00%20Manual.epub)

need to make a proper manual but this will suffice for now hopefully

## Menus

(5 blue pages 2 red 4 yellow)

#1, menu location is stock but additional features
- ISO -> can be stepped down to 50, Auto ISO can set a minimum shutterspeed
- Auto Bracketing -> Allows for 5 shot
- Drive Mode -> Interval timer -> time interval can go down to 1s from 15s & "times" is uncapped

#2
- Color mode -> 30+ additional modes, enable/disable/favorite, import custom LUTs
    - command dial toggles Off / On / Favorite, Left/Right reorders favorites or pages, OK applies
    - row 0 (`Import .cube LUT`) converts `.cube` files (up to `65^3`) from the SD card root straight into `LUT1.BIN`..`LUT8.BIN`
- Picture settings -> Filter Strength adjusts strength of color mode (`-1.0`..`+1.0`)
- White Balance -> on `Custom`, `Right` (menu) or `DISP` (QS) opens a submenu: `Measure White` (stock), or set `Color Temp.` (`2700`..`9000K`) instead, w/ `G/M` & `A/B` shift (`-9`..`+9`) on top of either
    - A/B is 5 mired a step, G/M 0.002 Duv; shifts only apply in Custom, a new `Measure White` resets them
    - leaving the submenu (MENU, half-press, ...) after a change sends the point to the camera's image processor, so it stalls for ~1 s

#3, film emulation settings menu
- Print paper -> w/ color negative film, the fully analogue method of processing involves projecting light through the flim onto RA-4 paper, this simulates that process
    - you can take a "flat" scan &/or emulate a raw negative if you'd like
    - w/ B&W films this switches darkroom toning papers instead
- Film Engine -> HW takes advantage of the builtin acceleration in the camera used for filters, but isn't as accurate, 3D handles colours in software w/ greater acuracy, but is slower
- Film Grain -> Simulated grain, strength low/medium/high are baked at build time
- Diffusion -> Attempts to simulate a diffusion filter a la gr HDF, uses the halation pipeline
- Halation -> Simulated Halation, strength low/medium/high are baked at build time
- X3 Fill Light -> local tonal lift/contrast (`+0.5` / `+1.0` / `-0.5`)

#4
- Grid Segment Display -> now opens a composable Live View overlay menu so you can stack overlays instead of picking just one
    - Grid Lines -> stock grids + diagonal
    - Aspect Mask -> `21:9 XPan`, `16:9 Cinema`, `1:1 Square`, `7:6`, `4:3`, `A Size`
    - Electronic Level -> live tilt bar off the internal accelerometer
    - Focus Peaking -> on/off, works at 1x & under magnified Live View (`4x`/`8x` loupe & Magnify; hw accelerated; color & sensitivity are in Yellow #1 -> Live View)
    - Exposure Assist -> `Zebra Pattern`, `RGB Histogram`, `False Color (IRE)`, `Luma Waveform`
        - `Luma Waveform` plots brightness (`0..100%` IRE, bottom to top) per image column (left to right) in a bottom-right scope; unlike a histogram it keeps horizontal position so you can see *where* across the frame shadows crush or highlights clip (brighter trace = more pixels, amber at 88..96% IRE, red at 97..100% clip; border turns red on clip or amber when Highlight Protect is trimming)
    - Center Mark -> `Off` / `Dot` / `Cross`
- Match LV Mask -> crops saved JPEGs (& playback previews) to match the active Aspect Mask, X3F stays full sensor

#5
- AEL Button Settings -> adds `Custom` (press right/OK to configure)
    - Tap Toggle -> quick-tap AEL in Live View to flip a toggle (defaults to Shutter Mode; can also bind Match LV Mask, Level, Focus Peaking, Exposure Assist, Film Engine, Distortion, Auto Horizon, Highlight Protect, Long Exp NR, Peaking Mode, MF DoF, AF-S Priority, Outer Frame, LCD Wake)
    - Hold + Dial -> hold AEL & spin the command dial in Live View to tweak any QS/film/LV setting on the fly
- Focus Settings -> submenu for all the focus stuff
    - AF Limit Mode -> moved here & unlocked on DP1M/DP2M (custom near/far bounds)
    - Focus Ring Control -> `Standard` or velocity-independent `Linear Fast` / `Linear Medium` / `Linear Fine`
    - Auto Magnification -> MF-only auto loupe when you turn the focus ring (`1s` / `2s` / `5s` / `Hold`, OK or half-press exits; AF+MF keeps stock S1-held loupe)
    - Focus Peaking Mode -> `Always`, `MF Only`, or `Zoom Only` (active only in 4x/8x Magnify & MF Auto Magnification loupe)
    - MF Distance / DoF -> live distance & hyperfocal DoF readout above the MF bar
    - AF-S Priority -> `Release` (stock) or `Focus` (won't fire unless AF locked; MF, Movie, & Snap Focus bypass it)
    - Snap Focus -> full-press snaps straight to `1.0m`..`5.0m`, dynamic `Hyperfocal` (tracks aperture), or `INF` w/o AF hunting; half-press still runs normal AF, & pressing all the way through mid-hunt aborts AF & snaps
    - Focus Bracketing -> automated focus stack (`Start Stack`, `Shutter Trigger` armed, `Step Size`, `Shots` 3..15, `Direction` Far/Near/Both)

Red #1 & #2 (Playback)
- stock

Yellow #1
- Custom QS -> configures all 4 banks (`QS1..QS4`, cycle banks w/ dial or left/right on the bank row) & lets you assign 16 extra cfw items (film controls, overlays, Diffusion, Quartz Date, Shutter Mode, Dynamic Range, etc.)
- Live View -> overlay appearance & low-light framing
    - Outer Frame -> `Semi-transparent` or `Black` bars outside the aspect mask
    - Zebra Pattern Level -> `95%` / `90%` / `100%` / `Dual` / `70%` IRE
    - Zebra Pattern Color -> `Orange` / `Red` / `Yellow` / `White`
    - Focus Peaking Level -> `Low` / `Medium` / `High` / `Auto`
    - Focus Peaking Color -> `Red` / `Yellow` / `White` / `Black`
    - Night Vision LV -> `+2 EV`, `+4 EV`, or `Astro 3fps` gain-boosted preview for framing in the dark
- LCD Wake Delay -> `3 sec.` (stock) or `0 sec.` (stops accidental dial/button bumps from waking the LCD in DISP-off mode)
- USB Mode -> `EOS` (default; identifies over USB as "Canon EOS 5D Mark II" so standard Canon EOS tethering / Live View / remote-capture software & `dp2m cam` work out of the box), `PTP` (native iOS/macOS photo import + `dp2m cam`, w/o EOS emulation), `MSC` (stock USB mass-storage drive)

Yellow #2
- Extended EXIF -> writes cfw film/FX notes into JPEG EXIF (`On` by default)
- Image Processing -> hardware ISP pipeline controls
    - Chroma NR / Luma NR -> `Standard` / `Off` / `Low` / `High`
    - Sharpness Mode -> `Standard` / `Off` (true zero) / `Anti-Halo` / `Clarity`
    - Dynamic Range -> classic `DR200`/`DR400` or fitted `DR100+`/`DR200+`/`DR400+` (curves fitted to the active mode's real white point; DR200/400 & DR200+/400+ step down w/ ISO, DR+ steps down to DR100+ at ISO 100)
    - DR+ Knee (`Auto`, `30%`..`90%`), DR+ Shoulder (`Even` / `Moderate` / `Soft` / `Follow Curve`), DR+ Highlight Limit (`0`..`-1.0 EV`) -> global shoulder tuning for DR+
    - Highlight Protect -> auto-trims exposure in P/A/S to keep highlights from clipping
    - X3F Compatibility Mode -> hides custom Color Mode IDs as stock Standard in X3F metadata so SPP / raw converters open them cleanly (`On` by default)
- Lens & Shutter
    - Vignette Comp. -> `Off` / `+1` / `+2` / `+3` corner lift
    - Distortion Correction -> `Off` / `On` hardware radial distortion correction
    - Shutter Mode -> `Mechanical` or silent `Electronic` (leaf shutter stays open, goes up to `1/8000s`, +0 shutter count; falls back to mechanical w/ flash)
    - Long Exposure NR -> `Auto` (stock dark frame every shot), `Off` (skip dark frame), or `Cached` (reuses one dark frame across matching shots for up to 5 min)
    - Auto Horizon -> automatically levels JPEGs in hardware using the accelerometer roll angle at shutter release
- Display & Power -> stock LCD Off / Auto Power Off, plus:
    - LCD Brightness -> expanded from `-3..+3` to `-5..+5` (keeps stock `-3..+3` 35..95% intact; `-4`/`-5` dim down to 20%/6% for dark shooting, `+4`/`+5` reach 98%/100%)
    - Pocket Lock -> requires holding `AEL` while powering on or the camera blinks green twice & powers right back off
    - QS Caption -> text caption for the focused QS slot (`Auto` = below the cross in Simplified Chinese & off in other languages; or pick `Below Cross` / `Lower Left` / `Upper Left` explicitly in any language)
    - Disable Dial/Encoder -> `Off` / `On` to silence erratic clicks from a worn physical command dial (emulated `DISP` dial still works)

Yellow #3
- Sound Settings -> moved here (replaces stock Video Mode)
- Quartz Date -> right under `Date / Time`, stamps a retro amber 7-segment date onto JPEGs (`'YY MM DD`, `YYYY MM DD`, `MM DD 'YY`, `DD MM 'YY`)

Yellow #4
- Imager Temp -> stock hidden sensor temp readout
- Shutter Count -> stock hidden real shutter count
- AEL Screenshot -> stock hidden OSD screenshot toggle
- DOOM -> launches `DOOM.BIN` off the SD card (controls in `README.md`)

## Controls & Shortcuts

- Quick Set (`QS1..QS4`) -> press `QS` to cycle all 4 banks (blue / orange / green / red). turning the dial on live-preview items (WB, Color Mode, Contrast/Sharpness/Saturation, overlays, Print Paper, Filter Strength) hides the center grid so you can actually see the preview, then pops back after ~1.8s idle
- Custom Modes (`C1..C3`, `F1`, `F2`) -> `MODE` strip adds `F1` & `F2` past `C1..C3`
    - saved per slot -> stock shooting settings (P/A/S/M, Color Mode, WB, ISO/Auto ISO, exposure comp, drive/bracket, metering, AF/MF mode, AF limit, quality/size, stock Grid Lines) + cfw Film/FX (`Print Paper`, `Film Engine`, `Film Grain`, `Diffusion`, `Halation`, `X3 Fill Light`, `Filter Strength`, `DuoTone` palette, `LUT` slot, `Match LV Mask`, `Quartz Date`, `Vignette Comp.`), Focus (`Focus Ring Control`, `Auto Magnification`, `Focus Peaking Mode`, `MF Distance / DoF`, `AF-S Priority`, `Snap Focus`), Lens/Shutter (`Distortion Correction`, `Shutter Mode`, `Long Exposure NR`, `Auto Horizon`, `45s..600s` shutter dial), `Slowest Shutter Limit`, `Extended EXIF`, & IQ (`Chroma NR`, `Luma NR`, `Sharpness Mode`, `Dynamic Range` mode, `Highlight Protect`)
    - global (shared across all modes) -> composable LV overlays (`Aspect Mask`, `Electronic Level`, `Focus Peaking` on/off, `Exposure Assist`, `Center Mark`), LV appearance (`Outer Frame`, Zebra/Peaking color & level, `Night Vision LV`), `DR+ Knee`/`Shoulder`/`Highlight Limit`, `Focus Bracketing` params, `QS1..QS4` assignments, `AEL Custom` tap/hold, Color Mode enable/favorites list, `Pocket Lock`, `X3F Compatibility`, `QS Caption`, `Disable Dial/Encoder`, `LCD Wake Delay`, `USB Mode`, & stock setup menus
- Exposure Comp -> expanded to `±5.0 EV` in 1/3 stops in P/A/S
- Long Exposures -> in `M` or `S`, turn the shutter dial past `30s` for `45s`..`600s` (press `OK` mid-exposure to end it early)
- Dial Emulation (broken/worn dials, works everywhere) -> short-tap `DISP` acts as normal `DISP`; hold `DISP` + `Left`/`Right` emulates Dial CCW/CW on any screen (LV aperture/shutter/zoom, QS values, Playback zoom, Color Mode fav toggle); long-hold `DISP` (~0.4s) toggles sticky one-handed `DIAL` mode (upper-right `DIAL` indicator, bare `Left`/`Right` turns the dial until `DISP`, `MENU`, `MODE`, `PLAY`, or shutter exits). pair w/ `Disable Dial/Encoder` -> `On` in Yellow #2 -> Display & Power if the physical encoder jumps on its own
- OK Shortcut -> defaults to `Magnify` after reset (still changeable in the stock menu)
- Custom `.cube` LUTs -> either convert on-camera (Blue #2 -> Color Mode -> `Import .cube LUT`) or on a computer w/ `dp2m lut in.cube LUT1.BIN` & drop `LUT1.BIN`..`LUT8.BIN` on the SD root

## Boot

- Safe Mode -> hold `MENU` + `DISP` while powering on. green LED blinks 3x & camera boots w/ all cfw settings at default (Pocket Lock off, USB Mode EOS, mechanical shutter, stock QS, P / Standard / 0 EV) while keeping language & date/time. saved to NOR on the next normal power-off
- Pocket Lock -> 2 quick green blinks then power-off means it's locked. hold `AEL` while powering on to unlock (`PLAY`, Safe Mode, `QS` + `MODE`, & `MENU` + `RIGHT` also bypass it)
- PLAY boot -> hold `PLAY` while powering on to boot straight into Playback (useful for `MENU -> Setup -> Firmware Update` or full reset w/o extending the lens)
- Camera Reset (Yellow #4 -> `Camera reset`):
    - plain `Yes` only resets stock blue-tab capture settings (cfw settings survive)
    - press `AEL` in the dialog first so it asks *Reset all camera settings to factory defaults?* -> `Yes` clears everything incl. cfw settings & sets language back to English (date/time & `LUTn.BIN` on SD stay). do a full reset after upgrading builds
- Emergency M6M flash -> hold `QS` + `MODE` while powering on w/ raw `C77FRM.bin` / `C78FRM.bin` / `C79FRM.bin` on the SD root (never rename `DPxMVxxx.bin` to `C7xFRM.bin`, see [docs/recovery.md](recovery.md)). w/o a flash file it boots on cfw defaults

## USB & CLI

- `EOS` (default) -> identifies over USB as "Canon EOS 5D Mark II" so standard Canon EOS tethering / Live View / remote-capture apps (& `dp2m cam`) work out of the box
- `PTP` -> native iOS/macOS photo import + `dp2m cam` CLI w/o EOS emulation (`info`, `ls`, `pull`, `screen`, `snap`, `peek`/`poke`, `nvram`, `raw`, `act`, `fpga`, `imager`, `hil`, `flash <pkg> [--stage-only|--confirm]`, `m5 diff|flash|arm|test`)
- `MSC` -> mounts the SD card as a regular USB mass-storage drive
- `dp2m cam` host side -> macOS goes through ImageCaptureCore (Swift helper, built on first run); Linux opens the camera's PTP interface directly (no extra packages)
    - access -> add `/etc/udev/rules.d/70-dp2m.rules` w/ `SUBSYSTEM=="usb", ATTR{idVendor}=="1003", MODE="0666"` (`PTP`) & `SUBSYSTEM=="usb", ATTR{idVendor}=="04a9", ATTR{idProduct}=="3199", MODE="0666"` (`EOS`), `sudo udevadm control --reload` & replug (or run it w/ `sudo`)
    - WSL2 -> attach from Windows w/ [usbipd-win](https://github.com/dorssel/usbipd-win): `usbipd list`, `usbipd bind --busid <id>` once (admin), then `usbipd attach --wsl --busid <id> --auto-attach` (re-attaches after the camera reboots, e.g. after `flash`)
    - no camera at hand -> `crates/dp2m/tests/integration/usbip.rs` is an emulated DP1M on USB/IP, to try the Linux / WSL side alone
    - desktop Linux -> quit gvfs / gphoto2 if they grab the camera first
- `dp2m cam m5` -> writes the image processor's (M5) films, LUTs & effects over USB w/o card & updater, only the 64 KB sectors that differ (a few seconds each)
    - `m5 diff <pkg>` only compares, `m5 flash <pkg>` writes, `m5 test` tries it on a sector nothing uses
    - full battery, `Auto Power Off` off, no shots until it's done (the shutter is blocked), then switch the camera off & on
    - interrupted? the camera still starts: run it again before you shoot. or use the SD updater
    - `--rescue` does the same through the M5's rescue program, which doesn't need the rest of the M5. try it once w/ `m5 test --rescue`. no shots after that until the camera has been switched off
    - M5 only, the rest of the camera's firmware (M6M) isn't touched. a package w/ changes in the M5's core gets refused & needs the SD updater (or `--rescue` after `m5 arm`), & so does the 1st build w/ this in it (or `dp2m installer`)
    - `m5 arm <pkg>` (optional, off by default) -> the M5 checks at every start if the last update of its core got to the end. if not it comes up w/ its rescue program instead of not at all, & `m5 flash <pkg> --rescue` gets it back ([recovery.md](recovery.md#cut-update-w-the-m5-start-up-check-on))
        - `<pkg>` = exactly what's in the camera. full battery, then switch it off & on
        - there's no way back but an update from stock's own flasher (going back to stock is still dp2m's, that leaves the check on. the update after it isn't). it changes where the M5 starts: if that goes wrong, the M5 is dead. done once so far, on a DP1M. never on a DP2M or DP3M
        - doesn't help w/ the 1st install of dp2m or w/ stock's updater, those erase the whole chip. so still don't pull the battery
- `dp2m installer <pkg> --out <dir>` -> a 1st install that doesn't erase the whole M5 at once. **done once so far, on a DP1M (w/ the battery out in the middle of 2). never on a DP2M or DP3M**
    - the steps w/ everything around them are in the [README](../README.md#first-install-from-stock-optional-recommended). `<pkg>` has to be from a build that has this command, older ones get refused: their rescue program can't get to the end of it
    - copy both files from `<dir>` to the card (`C7xFRM.bin`, & `DOOM.BIN` in place of the game), no other update file. full battery, USB out
    - 1: `Setup > Firmware Update`: only the `C7xFRM.bin` part (M6M), the M5 stays as it is. the camera restarts by itself. switch it off & delete `C7xFRM.bin` from the card. no photos yet, the shutter is locked
    - 2: `Setup > DOOM`, `OK`: the M5's part. rescue program first, then the M5 starts w/ that one & everything else follows, some minutes
    - 3: switch the camera off & on
    - cut in 2? on again & `Setup > DOOM` again. the one bad moment is `2/4 START ADDRESS`, 1-2 s. a cut in 1 is as bad as in any other update
    - the M5 starts like stock's again afterwards. used for an update w/ changes in the M5's core it leaves the start-up check on (`m5 arm`)
    - update of a camera that has dp2m already: both files on the card at the same time & only `Setup > DOOM`, no `Firmware Update` ([README](../README.md#updates-from-doom-optional)). `OK` for the M5's part, `OK` again for `C7xFRM.bin`, the camera restarts by itself. **done once so far, on a DP1M. never on a DP2M or DP3M**
        - w/o `C7xFRM.bin` next to it it's the M5's part alone, & one from another package gets refused
        - the 2nd part is stock's updater, told to leave the copy the camera runs from alone. a cut: the old one starts, `Setup > DOOM` again. the one bad moment is the very end, when it switches over to the new copy
        - `CAN'T TELL WHICH COPY`: stock's updater picks one itself, like in any other update
