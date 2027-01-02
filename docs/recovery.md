# Sigma Merrill (DP1M / DP2M / DP3M) boot recovery

ROM-verified recovery paths for DP1 Merrill (`C77`), DP2 Merrill (`C78`), & DP3 Merrill (`C79`), ordered from least invasive to hardware rescue. Addresses & key masks below were verified directly against stock `DP1MV104.bin`, `DP2MV105.bin`, & `DP3MV102.bin` (`BootMain` & `0xA000EA1A`/`0xA000EA88`).

## Symptom triage

| Symptom | Likely cause | Start at |
| --- | --- | --- |
| 2 quick green LED blinks, then immediate power-off | Pocket Lock active (on older builds, `PLAY`-only wake did not bypass Pocket Lock) | Step 1 (`AEL + Power`) |
| 1-2 green LED blinks, then power-off even w/ `AEL` held | Battery voltage sag during early `BootMain` battery check (`r5 == 0`, 2 s delay, PMIC off) | Step 2 (fresh battery, no SD) |
| Green LED on / lens extends, dark LCD | `LCD Off` w/ `0 sec.` wake, or corrupt display/UI state | Step 2 (`DISP`/`MENU`), Step 3 (Safe Mode), Step 4 (`MENU + RIGHT` USB) |
| Stuck on "Now loading... 2/2", red LED blinking fast | M5 not answering, its NOR is probably erased or half written (no update from the card can fix that) | Leave it on for 20 min first, then [Step 5, stuck in the updater](#stuck-in-the-updater-22) to get menus & live view back; capture needs the M5 |
| "Firmware update has failed." + code | see the code table in [hardware.md](hardware.md#1-firmware-package--updater) | `0002` w/ a stock package or `0006`: wait 10 min before removing the battery |
| Hang or crash during boot | Corrupt NVRAM / custom NOR record, or bad M6M image | Step 3 (Safe Mode), Step 5 (`QS + MODE` flasher) |
| Menus & live view work, capture hangs after an interrupted `dp2m cam m5 flash` | Bank A of the M5 half written, the M5 itself is fine | Take the battery out for a moment, run `dp2m cam m5 flash <pkg>` again before the next shot, or do a normal update |
| Menus & live view work, shutter locked, after `dp2m installer`'s `DOOM.BIN` got cut or before it was run | M5 still stock or half written, its rescue program runs | Fresh battery, same card, `Setup > DOOM` & `OK` again: it goes on where it was. Or `dp2m cam m5 flash <same dp2m package> --rescue`, once it's past `2/4`. The 1st one worked on a DP1M, the 2nd one is emulator-tested only |
| An update from `Setup > DOOM` (`DOOM.BIN` & `C7xFRM.bin`) got cut | In the M5's part: menus & live view work, shutter locked or shots hang. On `1/2`: the old M6M still starts | Fresh battery, same card, no photos, `Setup > DOOM` & `OK` again. Emulator-tested only. Nothing starts at all: cut in NAND block 0 at the very end, Step 6 |
| Update got cut on a camera w/ the M5 start-up check on (`dp2m cam m5 arm`): "Firmware update has failed." + `0002` every time, or menus & live view work but the shutter is locked | Core of the M5 half written, its rescue program runs | [Step 5, w/ the start-up check](#cut-update-w-the-m5-start-up-check-on) |
| Menus & live view work, capture hangs after a failed update | M5 NOR erased or half written | [Step 7](#step-7-dead-m5-nor-erased-or-half-written) |
| No LED activity on a fresh battery | Power rail / contacts / NAND Block 0 IPL corruption | Step 2 (clean contacts), Step 6 (hardware rescue) |

Merrill NVRAM lives in **NAND flash** (FTL Bank 0, block `0x46`), not battery-backed RAM. Pulling the battery or discharging the RTC backup capacitor resets the clock only; it does not clear settings or Pocket Lock.

## Step 1: Pocket Lock bypass (`AEL + Power`)

Hold **`AEL`** while pressing **`Power`** (keep held ~1 s).

- Works on all CFW builds whether Pocket Lock is enabled or not.
- On older builds (before the `PLAY`-wake snapshot fix), stock `nv_init_load` overwrote `M_NV_BLOCK+0x3E4` (`boot_mode`) w/ `0` before `boot_pocket_lock_hook` ran, so **`PLAY` alone did not bypass Pocket Lock**. Boot w/ **`AEL + Power`** & disable Pocket Lock in `Setup P2 -> Display & Power -> Pocket Lock`.
- On current builds, both `AEL + Power` & `PLAY`-only wake bypass Pocket Lock.

## Step 2: Basic checks (dark LCD / SD / battery)

1. Wait ~3 s after pressing Power, then press **`DISP`**, **`MENU`**, **`QS`**, or **`PLAY`** (wakes LCD if `LCD Off` + `0 sec.` wake is active).
2. Power off, remove the **SD card**, & boot w/ **`AEL + Power`** (rules out bad `LUT/` files or an SD hang).
3. Test w/ a **freshly charged battery** & clean contacts (voltage sag during early `BootMain` triggers the low-battery shutdown path before LCD bringup).

## Step 3: CFW Safe Mode (`MENU + DISP`)

Hold **`MENU` + `DISP`** while pressing **`Power`** until the green LED blinks 3x (builds w/ Safe Mode).

Inside `nv_load_copy` (before custom state & Pocket Lock run):
- Skips custom NOR records (`cs_reset()`, disabling Pocket Lock, custom QS, favorites, & overlays).
- Zeroes custom NVRAM `+0x04..+0x13` (forces **USB Mode = EOS** & **Shutter = Mechanical**).
- Resets extended shooting fields (`P` mode, `Standard`, `0.0 EV`, bracketing/grid off, stock `QS1`/`QS2`).
- Blinks the green LED 3x & continues normal boot.

## Step 4: Forced USB PTP recovery (`MENU + RIGHT`)

Hold **`MENU` + `RIGHT`** while pressing **`Power`** (combine w/ **`AEL`** if Pocket Lock may be active on an older build, since Pocket Lock runs earlier in `BootMain`).

- Stock `BootMain` (DP3M `0xA0165FAE`) sets the non-persistent runtime USB mode flag to `2` (standalone PTP), overriding any NVRAM `MSC` setting for that boot.
- On CFW, `usb_mode_hook` preserves stock mode `2` & exposes the `0x9501..0x9507` HIL bridge even w/ a dark LCD.
- Connect USB & inspect/reflash from a host:

```sh
dp2m cam info
dp2m cam flash DP3MV102.bin --confirm   # or DP1MV104.bin / DP2MV105.bin
```

## Step 5: Stock headless early-boot M6M flasher (`QS + MODE`)

> **BRICK HAZARD: NEVER rename `DP1MV104.bin` / `DP2MV105.bin` / `DP3MV102.bin` to `C77FRM.bin` / `C78FRM.bin` / `C79FRM.bin`.**
>
> Stock validator `0xA000EA1A` checks for `"SIGMA.CO"` at offset `0` & skips `+0x80` to verify `"FUJITSU!"`, so it accepts a `SIGMA.CO`-headed package. Stock flasher `0xA000EA88` then flashes from **file offset `0`** without skipping `+0x80`, overwriting NAND Block 0 IPL w/ the 128 B `SIGMA.CO` header & bricking M6M.
>
> Always extract the raw `8,519,680` B (`0x820000` B) `FUJITSU!`-headed slice & verify its header & size before copying to SD.
>
> Current CFW builds also hook the `QS + MODE` & `Setup > Firmware Update` validators before NAND erase: `QS + MODE` rejects `SIGMA.CO`-headed or truncated `C7xFRM.bin` (5 fast LED blinks), `Setup > Firmware Update` verifies model match, full package size, final M6M `FUJITSU!` magic, & full M5 checksum, & USB staging deletes incomplete or CRC-mismatched files. Older CFW & stock builds do not have these guards.

Stock `BootMain` (DP1M `0xA0165BCE`, DP2M `0xA01659B6`, DP3M `0xA0165ED6`) checks **`QS` + `MODE`** before lens, FPGA, LCD, & UI bringup. If held & the matching raw M6M image exists in the FAT32 SD root, it flashes M6M directly to NAND headlessly (no LCD, no LED progress, no auto-reboot).

### Extracting the raw M6M image from stock firmware

| Model | Stock package | SD root file | Package offset | Size | `dd` extraction command | Stock CRC-32 |
| --- | --- | --- | --- | --- | --- | --- |
| DP1M | `DP1MV104.bin` | `C77FRM.bin` | `0x011A4100` | `8,519,680` B | `dd if=DP1MV104.bin of=C77FRM.bin bs=256 skip=72257 count=33280` | `0xadba16ea` |
| DP2M | `DP2MV105.bin` | `C78FRM.bin` | `0x010A4100` | `8,519,680` B | `dd if=DP2MV105.bin of=C78FRM.bin bs=256 skip=68161 count=33280` | `0x1c4ee1e5` |
| DP3M | `DP3MV102.bin` | `C79FRM.bin` | `0x010A4100` | `8,519,680` B | `dd if=DP3MV102.bin of=C79FRM.bin bs=256 skip=68161 count=33280` | `0x2c6e00a0` |

Verify before copying to SD:

```sh
head -c 8 C79FRM.bin   # must print: FUJITSU!
wc -c C79FRM.bin       # must print: 8519680
```

### Flashing steps

1. Copy only the verified `C77FRM.bin` / `C78FRM.bin` / `C79FRM.bin` to the root of a FAT32 SD card.
2. Insert a **fully charged battery** & the SD card.
3. Hold **`QS` + `MODE`** while pressing **`Power`** (on older builds where Pocket Lock may be active, hold **`AEL` + `QS` + `MODE`**; current builds pass `QS + MODE` through automatically).
4. Release after ~2 s & **wait 45 seconds untouched** (no LCD/LED feedback & no auto-reboot).
5. Remove the battery, **delete `C7xFRM.bin` from the SD card**, reinsert the battery, & power on.
6. After booting stock M6M, run a normal stock firmware update (`DP1MV104.bin` / `DP2MV105.bin` / `DP3MV102.bin` or `Firm.bin`) if custom M5Slave was also installed.

### Stuck in the updater (2/2)

A camera that keeps coming back to "Now loading... 2/2" runs the bridge M6M, which has no `QS + MODE` check. It doesn't need one: if the raw `C7xFRM.bin` from above is the **only** update file on the card, it flashes that on a normal power-on, w/o talking to the M5.

1. Same file, same checks & same brick hazard as above. No `DPxMVxxx.bin`, `C7x_M6M5.bin` or `Firm.bin` on the card.
2. Fully charged battery, power on, wait for "Firmware update is complete." & the power-off.
3. Delete `C7xFRM.bin` from the card & power on.

The bridge ignores the result of this write: if it comes back to the updater, the file was missing or rejected. Menus & live view work after that, but capture hangs on "Processing" until the M5 is flashed again. One DP2M got back to the menus this way ([#26](https://github.com/shaunsingh/sigma-dp2m-cfw/issues/26), w/ `QS + MODE` held, which the bridge doesn't read). Flashing w/o any keys works on a DP1M w/ a live M5 & dp2m's bridge; w/ a dead M5 or the stock bridge it's from disassembly.

### Cut update w/ the M5 start-up check on

Only for cameras where `dp2m cam m5 arm` was run before (see [usage.md](usage.md#usb--cli)). After a cut in the M5's core it starts w/ its rescue program, & that one takes the core over USB. Another try from the card can't work: the bridge gets nothing but errors from the M5 & stops w/ `0002`.

1. Still in the updater? Get the M6M back first, w/ the raw `C7xFRM.bin` as in [Stuck in the updater](#stuck-in-the-updater-22). Cut it out of the **dp2m** package that was being installed (same `dd` command, other CRC-32): stock's M6M doesn't have the USB part.
2. Fully charged battery, `Auto Power Off` off, connect USB. Menus & live view work, the shutter is locked.
3. `dp2m cam m5 flash <same dp2m package> --rescue`. Got interrupted? Run it again, that's what it's for.
4. Switch the camera off & on.

On a DP1M this worked w/ a core write that was left open on purpose. Real cuts, step 1 from this state, DP2M & DP3M are emulator-tested only.

### Headless M5Slave + M6M recovery via Bridge M6M (ROM-derived, not hardware-tested)

Each stock `DPxMVxxx.bin` contains a stock **Bridge M6M** slice starting at `0x80`: on DP1M it is `9,568,256` B (`0x920000` B; `dd if=DP1MV104.bin of=C77FRM.bin bs=128 skip=1 count=74752`, CRC-32 `0x451a2743`), & on DP2M/DP3M it is `8,519,680` B (`0x820000` B; `dd if=DPxMVxxx.bin of=C7xFRM.bin bs=128 skip=1 count=66560`, CRC-32 `0xba7016d6` DP2M / `0x8846be86` DP3M). Flashing that raw `FUJITSU!` Bridge slice via `QS + MODE` w/ the stock `DPxMVxxx.bin` on the same SD card should boot the stage-2 updater on the next power-on to reflash both M5Slave & final M6M headlessly. Prefer recovering final M6M first whenever the LCD works.

## Step 6: External NAND rescue (last resort)

If NAND Block 0 IPL is corrupted or M6M cannot reach `BootMain`, software button combos cannot run.

- M6M boots from a TSOP-48 8-bit SLC NAND (ROM ID table supports Hynix `0xAD 0xF1`, Micron `0x2C 0xCA`/`0xDA`, Toshiba `0x98 0xA1`).
- **Dump the full NAND before writing anything.** FTL Bank 1 (`AdjustData`) & Bank 2 (`Camfile`) hold unique per-body sensor/lens/AF factory calibration.
- There's room for the M6M 3 times (`0xA0000000..0xA0800000`, 64 blocks each, from block 1, 149 & 297 on, bad ones skipped) & block 0 says which one starts ([hardware.md](hardware.md#1-firmware-package--updater)). The others are from older updates or blank. A cut in block 0 leaves them as they are.
- M6M UART console code is compiled out in retail ROMs; external NAND reprogramming or Sigma service is the only path past a corrupted IPL.

## Step 7: Dead M5 (NOR erased or half written)

The M6M works (menus & live view), capture hangs. (Shutter locked instead & the start-up check was on? That's [Step 5](#cut-update-w-the-m5-start-up-check-on).) The flasher runs on the M5 itself, so no update from the card can fix this; the NOR has to be written w/ an external programmer. A plain firmware image isn't enough: the NOR also holds the camfile & AdjustData of that one camera, & the camfile inside every firmware package belongs to a different body. The M6M keeps copies of both in its NAND.

**Status: on a DP1M w/ a working M5 the image built from the NAND matches the camera's own NOR byte for byte, except the custom WB. DP2M & DP3M are emulator-tested only, & nobody has written a chip this way yet.**

1. Get the menus back w/ a raw `C7xFRM.bin` from a dp2m build (Step 5). The stock image can't start the applet.
2. `cargo run --release -- rescue applet --out out/rescue`, copy `out/rescue/DOOM.BIN` to the card (it replaces the game), `Setup > DOOM`, `OK`. It writes `M6MCAL.BIN` & reads it back. NAND & NOR are only read. `ADJUST` & `CAMFILE` should say `SAME`; `SETTINGS` or `CONVERTED` may be `DIFFERENT`, those 2 aren't needed. On a dead M5 leave w/ `MENU` after that.
3. `cargo run --release -- rescue image DPxMVxxx.bin --nand M6MCAL.BIN --out out/rescue`. Keep `M6MCAL.BIN` somewhere safe.
4. Whoever writes the chip: dump it first, then write `m5nor-be.bin` or `m5nor-le.bin` (8 MB each, chip address order). The right one shows the words `4643 4d62` at word address `080002` in the programmer. Part number & package are unknown, the driver says 64 Mbit x16, AMD command set, bottom boot.
5. Once photos save again, run the normal update w/ the same `DPxMVxxx.bin` so both chips match, & set the custom WB again (it only lives in the NOR).

On a camera w/ a working M5 the applet can also copy the NOR to `M5NOR.BIN`. That is a full backup, & `rescue image ... --nor M5NOR.BIN` shows if the rebuilt image matches it.
