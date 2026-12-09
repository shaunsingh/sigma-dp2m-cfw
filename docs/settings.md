# Camera Settings Guide · 相机设置手册

This guide covers every setting dp2m adds to or changes on the camera, relative to the stock Merrill firmware. English and Simplified Chinese are side by side. Each label is written as the camera shows it: the English label first, then the label shown when the camera language is 简体中文.

本手册说明 dp2m 相对原厂 Merrill 固件新增或改动的每一项相机设置，中英文对照。菜单名按相机上的显示书写：先写英文菜单名，再写相机语言设为简体中文时显示的中文菜单名。

**Defaults · 默认值** — A setting added by dp2m starts at the first option in its list, unless this guide gives another default. Stock settings keep their stock defaults.
除非另有说明，dp2m 新增设置的默认值都是列表中的第一项；原厂设置保持原厂默认值。

**Pages · 页码** — Shooting pages are numbered 1–5, Playback pages 1–2 and Setup pages 1–4, counting from the left of each tab. dp2m inserts the Film page as Shooting page 3.
拍摄菜单有 5 页，回放菜单 2 页，设定菜单 4 页，均从各标签的最左页数起。dp2m 把胶片页插入为拍摄菜单第 3 页。

**Model · 机型** — Everything here applies to DP1M, DP2M and DP3M unless a model is named. Some items can be removed when the firmware is built (`dp2m.fnl`); they are marked *build option* · *构建选项*.
除非注明机型，本手册内容同样适用于 DP1M、DP2M 和 DP3M。部分项目可以在构建固件时（`dp2m.fnl`）去掉，标为 *build option* · *构建选项*。

## Contents · 目录

1. [Menu map · 菜单总览](#1-menu-map--菜单总览)
2. [Color modes · 色彩模式](#2-color-modes--色彩模式)
3. [Film page · 胶片页](#3-film-page--胶片页)
4. [Picture Settings: Color Effect · 图像设定：色彩效果](#4-picture-settings-color-effect--图像设定色彩效果)
5. [Image Processing · 图像处理](#5-image-processing--图像处理)
6. [Lens & Shutter · 镜头与快门](#6-lens--shutter--镜头与快门)
7. [Focus Settings · 对焦设定](#7-focus-settings--对焦设定)
8. [Exposure additions · 曝光扩展](#8-exposure-additions--曝光扩展)
9. [AEL Custom · AEL 自定义](#9-ael-custom--ael-自定义)
10. [Grids and HUD · 网格与取景辅助](#10-grids-and-hud--网格与取景辅助)
11. [Live View · 实时取景](#11-live-view--实时取景)
12. [Quick Set · QS 快速设定](#12-quick-set--qs-快速设定)
13. [Setup pages · 设定菜单](#13-setup-pages--设定菜单)
14. [Other Settings · 其他设置](#14-other-settings--其他设置)
15. [What custom modes save · 自定义模式保存的内容](#15-what-custom-modes-save--自定义模式保存的内容)
16. [Language and recovery · 语言与恢复](#16-language-and-recovery--语言与恢复)

---

## 1. Menu map · 菜单总览

| Page · 页 | Added or changed · 新增或改动 |
|---|---|
| Shooting 1 · 拍摄第 1 页 | ISO Sensitivity · ISO 感光度: `ISO 50` row · 新增 `ISO 50`<br>ISO Auto Range · ISO 自动范围: Slowest Shutter Limit · 最慢快门速度<br>Auto Bracketing › Bracketing Order · 自动包围曝光设定 › 包围次序: three 5-shot orders · 三种 5 张顺序 |
| Shooting 2 · 拍摄第 2 页 | Color Mode · 色彩模式: moved to the first row, 43 added modes · 移到第一行，新增 43 个模式<br>Picture Settings · 图像设定: Color Effect · 色彩效果 |
| Shooting 3 · 拍摄第 3 页 | **Film page (new) · 胶片页（新增）** |
| Shooting 4 · 拍摄第 4 页 | Grid Segment Display · 网格画面显示: 14 added modes · 新增 14 种<br>**Image Processing (new) · 图像处理（新增）** |
| Shooting 5 · 拍摄第 5 页 | AEL Button Settings · AEL按键设定: `Custom` · 自定义<br>**Focus Settings (new) · 对焦设定（新增）**: AF Limit Mode and Speed Priority AF moved here · AF 极限模式和速度先决 AF 移入此处<br>**Lens & Shutter (new) · 镜头与快门（新增）** |
| Playback 2 · 回放第 2 页 | OK Shortcut · OK 快速设定: factory default is now Image Magnification · 出厂默认改为图像放大 |
| Setup 1 · 设定第 1 页 | Custom Mode Setting · 自定义模式设定: adds F1, F2 · 新增 F1、F2<br>Custom QS · 自定义 QS: QS3, QS4 and 12 added items · QS3、QS4 及 12 个新增项目<br>**Live View · 实时取景**, **Color Modes · 色彩模式列表**, **USB Mode · USB 模式** (new · 新增)<br>Sound Settings moved to Setup 3 · 声音设定移到设定第 3 页 |
| Setup 2 · 设定第 2 页 | **Pocket Lock · 防误触锁定** (new · 新增) |
| Setup 3 · 设定第 3 页 | Sound Settings replaces Video Mode · 声音设定取代视频模式<br>**Quartz Date · 日期印记** (new · 新增) |
| Setup 4 · 设定第 4 页 | Imager Temperature Display · 传感器温度显示<br>Display Shutter Count · 快门累计次数显示<br>Save screenshot(AEL Key) · AEL 键保存截图<br>**Other Settings · 其他设置** (new · 新增) |

---

## 2. Color modes · 色彩模式

**Where · 位置**: Shooting 2 › Color Mode · 拍摄第 2 页 › 色彩模式. Also on Quick Set and AEL Hold + Dial · 也可在 QS 和 AEL 按住 + 转盘中调整.

The 43 added modes follow the stock modes in this order. Film names stay in English in every language.
43 个新增模式按下表顺序排在原厂模式之后。胶片名在所有语言下都显示英文。

| Group · 类别 | Modes · 模式 |
|---|---|
| Quattro backports · Quattro 移植 | FOV Classic Yellow (FOV黄色经典), Cinema (电影), Sunset Red (日落红), Forest Green (森林绿), Teal & Orange (青橙) |
| Sigma fp / BF looks · Sigma fp / BF 风格 | Powder Blue (粉蓝), Warm Gold (暖金), Rich (浓郁), Calm (柔和), 709 Look (709 风格) |
| DuoTone · 双色调 | DuoTone (双色调) |
| Optical-filter B&W · 滤镜黑白 | True Mono (纯黑白), Mono Yellow #8, Mono Orange #21, Mono Red #25, Mono Green #11 (黑白 黄/橙/红/绿滤镜) |
| Slide film · 反转片 | Velvia 100, Provia 100F, Ektachrome 100, Kodachrome 64 |
| Color negative · 彩色负片 | Portra 160, Portra 400, Portra 800, Portra 800 +1, Portra 800 +2, Gold 200, UltraMax 400, Ektar 100, Verita 200D, Vision3 50D, Vision3 250D, Vision3 200T, Vision3 500T, Pro 400H, Superia X-TRA, Fujicolor C200 |
| B&W silver · 黑白银盐 | Kodak Tri-X 400, Ilford HP5 Plus, Fuji Acros 100, Kodak T-Max 100, Rollei Retro 80S |
| Your own LUT · 自定义 LUT | SD Custom LUT (SD 卡自定义 LUT) |
| Top layer B&W · 顶层黑白 | BTOP |

- **Negatives and B&W silver** are printed on a paper chosen on the Film page (section 3).
  彩色负片和黑白银盐会"印放"到胶片页所选的相纸上（第 3 节）。
- **SD Custom LUT** applies `LUT1.BIN`…`LUT8.BIN` from the SD card root; choose the slot on the Film page. Make the files on a computer with `dp2m lut`, or on the camera with Setup 4 › Other Settings › Import .cube LUT (section 14). **The LUT is applied only when Film Engine is `3D Spectral (Slow)`**; with `HW (Fast)` the picture comes out as plain Standard. Live view shows no preview of the LUT.
  SD 卡自定义 LUT 读取存储卡根目录下的 `LUT1.BIN`…`LUT8.BIN`，槽位在胶片页选择。文件可以在电脑上用 `dp2m lut` 生成，也可以在相机上用 设定第 4 页 › 其他设置 › 导入 .cube LUT 生成（第 14 节）。**只有胶片引擎设为"3D 光谱 (慢速)"时才会套用 LUT**；设为"硬件 (快速)"时照片就是普通的标准色彩。实时取景不预览 LUT 效果。
- **BTOP** is black-and-white from the Foveon top layer only.
  BTOP 是只用 Foveon 顶层感光数据的黑白模式。
- Hide modes you never use, or mark favorites, in Setup 1 › Color Modes (section 13). *Build option*: modes can also be left out of the build.
  不用的模式可以在 设定第 1 页 › 色彩模式列表 中隐藏，也可以设为收藏（第 13 节）。*构建选项*：也可以在构建时直接去掉某些模式。

---

## 3. Film page · 胶片页

**Where · 位置**: Shooting 3 · 拍摄第 3 页. Rows in order · 行序: Paper row · 相纸行, Film Engine, Film Grain, Highlight Diffusion, Halation, X3 Fill Light.

These settings act on the in-camera JPEG. The X3F raw data is not changed. Grain, halation, diffusion, fill light and engine are not shown in live view.
这些设置作用于机内生成的 JPEG，X3F 原始数据不受影响。颗粒、光晕、高光柔化、补光和胶片引擎在实时取景中没有预览。

### Paper row · 相纸行

The title and the list depend on the current color mode · 标题和选项随当前色彩模式变化:

| Color mode · 色彩模式 | Title · 标题 | Options · 选项 |
|---|---|---|
| Stock, Quattro, fp, mono, slide, BTOP · 原厂、Quattro、fp、黑白滤镜、反转片、BTOP | Print Paper · 相纸 | `Off` · 关闭 |
| Color negative · 彩色负片 | Print Paper · 相纸 | `Auto: <paper>` · 自动: <相纸>, `Flat Scan` · 平坦扫描, `Raw Negative` · 原始负片, Endura Premier, Ektacolor Edge, Supra Endura, Portra Endura, Crystal Archive, Kodak 2383, Kodak 2393, Ultra Endura |
| B&W silver · 黑白银盐 | Darkroom Paper · 暗房相纸 | `Auto: <paper>`, `Flat Scan`, `Raw Negative`, Neutral Fiber (中性纤维相纸), Selenium Tone (硒调色), Warmtone Fiber (暖调纤维相纸), Platinum Cool (冷调铂金), Grade 4 Punch (4 号硬调), Grade 1 Soft (1 号软调), Split Sepia (分离褐调), Lith Print (Lith 印相) |
| SD Custom LUT · SD 卡自定义 LUT | LUT Slot · LUT 槽位 | `Auto: LUT1.BIN`, LUT1.BIN … LUT8.BIN |
| DuoTone · 双色调 | DuoTone Palette · 双色调色板 | `Auto: <palette>`, #1 Navy/Orange (藏青/橙), #2 Forest/Amber (森林绿/琥珀), #3 Violet/Yellow (紫/黄), #4 Teal/Yellow (青/黄), #5 Teal/Mint (青/薄荷绿), #6 Crimson/Aqua (绯红/水蓝), #8 Cyanotype (蓝晒), #9 Midnight/Pink (午夜蓝/粉) |

**Default · 默认**: `Auto`.

- `Auto` uses the paper that suits the film, for example Portra Endura for the Portra films and Kodak 2393 for the Vision3 films. *Build option*: the automatic paper of each film can be changed.
  `自动` 使用与胶片匹配的相纸，例如 Portra 系列配 Portra Endura，Vision3 系列配 Kodak 2393。*构建选项*：可以修改每种胶片的自动相纸。
- The choice is shared by every film of the same kind: a paper picked for one color negative applies to all color negatives.
  同一类胶片共用一个选择：给某个彩色负片选的相纸会作用于所有彩色负片。
- `Flat Scan`: no paper. A low-contrast positive, like a flat lab scan of the negative.
  `平坦扫描`：不经过相纸，输出低反差的正像，相当于冲扫店的平扫。
- `Raw Negative`: the negative itself (orange mask for color, inverted for B&W). Live view shows a flat positive instead. Quartz Date is not printed.
  `原始负片`：输出负片本身（彩色带橙色片基，黑白为反相）。实时取景显示的是平坦正像。不打印日期印记。
- With `Flat Scan` or `Raw Negative`, Film Engine has no effect.
  选 `平坦扫描` 或 `原始负片` 时，胶片引擎不起作用。
- Paper, toning and DuoTone changes show in live view; LUT slots do not.
  相纸、调色和双色调的改动在实时取景中可见；LUT 槽位不可见。

### Film Engine · 胶片引擎

`HW (Fast)` · 硬件 (快速) / `3D Spectral (Slow)` · 3D 光谱 (慢速) — Default · 默认: `HW (Fast)`.

`3D Spectral` adds a 3D color LUT on top of the hardware matrix and curve, for slide films, color negatives, SD Custom LUT and the Powder Blue / Warm Gold / Rich / Calm looks. It has no effect on other modes, and is required for SD Custom LUT. It adds about 10 s of processing per shot.
`3D 光谱` 在硬件矩阵和曲线之外再套用一个 3D 色彩 LUT，作用于反转片、彩色负片、SD 卡自定义 LUT，以及粉蓝 / 暖金 / 浓郁 / 柔和四种风格；对其他模式无效。使用 SD 卡自定义 LUT 时必须选它。每张照片约增加 10 秒处理时间。

### Film Grain · 胶片颗粒 / Halation · 光晕

`Off` · 关闭 / `Auto` · 自动 / `Low` · 低 / `Medium` · 中 / `High` · 高 — Default · 默认: `Off`.

Film Grain adds grain. Halation adds the glow around bright highlights, with a red, neutral or amber tint that depends on the mode. `Auto` uses the strength that belongs to the selected film; `Low` / `Medium` / `High` change only the strength. Both work with every color mode, stock modes included.
胶片颗粒添加颗粒感。光晕在强高光周围加一圈光晕，偏红、中性或偏琥珀色，取决于所选模式。`自动` 使用所选胶片自带的强度；`低` / `中` / `高` 只改强度，颗粒质感和光晕色调仍随胶片。两者对所有色彩模式都有效，包括原厂模式。

### Highlight Diffusion · 高光柔化

`Off` · 关闭 / `1/8` / `1/4` / `1/2` — Default · 默认: `Off`.

A diffusion filter, like the GR HDF: highlights above about 70 % brightness bloom softly into their surroundings. The fraction is the strength. Works with every color mode.
模拟柔光镜（类似理光 GR 的 HDF）：亮度高于约 70% 的区域向周围柔和溢散。分数表示强度。对所有色彩模式有效。

### X3 Fill Light · X3 补光

`Off` · 关闭 / `+0.5` / `+1.0` / `-0.5` — Default · 默认: `Off`.

Like the Fill Light slider in Sigma Photo Pro: a local tone adjustment that lifts dark areas and holds back bright ones, mostly in the midtones. `-0.5` works the other way and adds local contrast. With Extended EXIF on, the value is written to the maker note.
类似 Sigma Photo Pro 的 Fill Light（补光）滑块：局部影调调整，提亮暗部、压住亮部，主要作用于中间调。`-0.5` 方向相反，增加局部反差。开启扩展 EXIF 时，数值会写入 MakerNote。

### Processing time · 处理时间

Estimated extra processing time per shot, from emulator measurements (DP2M; the base is about 8.5 s) · 每张照片额外处理时间的估算（基于模拟器测量，DP2M，基准约 8.5 秒）:

| Setting · 设置 | Extra time · 额外时间 |
|---|---|
| Film Grain · 胶片颗粒 | ≈ +3.6 s |
| Halation · 光晕 | ≈ +2.5 to +5.6 s |
| Highlight Diffusion 1/4 · 高光柔化 1/4 | ≈ +6.2 s |
| Raw Negative · 原始负片 | ≈ +6.3 s |
| 3D Spectral · 3D 光谱 | ≈ +9.8 s |
| 3D Spectral + Halation + Grain · 3D 光谱 + 光晕 + 颗粒 | ≈ +15.3 s |

---

## 4. Picture Settings: Color Effect · 图像设定：色彩效果

**Where · 位置**: Shooting 2 › Picture Settings › Color Effect · 拍摄第 2 页 › 图像设定 › 色彩效果 (4th row, after Contrast, Sharpness, Saturation · 第 4 行，在对比度、清晰度、饱和度之后). Also on Quick Set (shown as `CFX`) and AEL Hold + Dial · 也可在 QS（显示为 `CFX`）和 AEL 按住 + 转盘中调整.

Slider `-1.0` … `±0.0` … `+1.0` in 0.2 steps — Default · 默认: `±0.0`. OK applies, MENU cancels · OK 确认，MENU 取消.

Sets how strong the current mode's look is: `+1.0` is 1.5 × the look, `-1.0` is 0.25 ×. It scales the mode's color matrix, tone curve, 3D LUT, toning and DuoTone colors. It has no effect on stock Standard and B&W. The change shows in live view.
调节当前模式风格的强度：`+1.0` 为 1.5 倍，`-1.0` 为 0.25 倍。缩放的对象包括该模式的色彩矩阵、色调曲线、3D LUT、调色和双色调颜色。对原厂标准和黑白模式无效。改动会在实时取景中显示。

---

## 5. Image Processing · 图像处理

**Where · 位置**: Shooting 4 › Image Processing · 拍摄第 4 页 › 图像处理.

| Setting · 设置 | Options · 选项 | Default · 默认 |
|---|---|---|
| Chroma NR · 色度降噪 | Standard 标准 / Off 关闭 / Low 低 / High 高 | Standard |
| Luma NR · 亮度降噪 | Standard 标准 / Off 关闭 / Low 低 / High 高 | Standard |
| Sharpness Mode · 锐化模式 | Standard 标准 / Off 关闭 / Anti-Halo 抑制白边 / Clarity 清晰感 | Standard |
| Dynamic Range · 动态范围 | Off 关闭 / DR200 / DR400 / DR100+ / DR200+ / DR400+ | Off |
| DR+ Knee · DR+ 拐点 | Auto 自动 / 30% … 90% | Auto |
| DR+ Shoulder · DR+ 肩部 | Even 均匀 / Moderate 适中 / Soft 柔和 / Follow Curve 跟随曲线 | Moderate |
| DR+ Highlight Limit · DR+ 高光上限 | 0 EV / -0.25 EV / -0.5 EV / -1.0 EV | 0 EV |
| Highlight Protect · 高光保护 | Off 关闭 / On 开启 | Off |
| Extended EXIF · 扩展 EXIF | On 开启 / Off 关闭 | On |

### Chroma NR · 色度降噪 / Luma NR · 亮度降噪

Color-noise and luminance-noise reduction in the camera's hardware. `Standard` is the stock strength, `Low` is weaker, `High` is stronger, and `Off` turns it off. JPEG only; no extra processing time.
机内硬件的色彩噪点和亮度噪点降噪。`标准` 为原厂强度，`低` 更弱，`高` 更强，`关闭` 不降噪。只影响 JPEG，不增加处理时间。

### Sharpness Mode · 锐化模式

`Standard` is the stock edge enhancement. `Off` turns edge enhancement off, whatever the Sharpness value in Picture Settings is. `Anti-Halo` limits the bright overshoot, so there are fewer white halos along edges. `Clarity` sharpens with a wider radius for more midtone bite. JPEG only.
`标准` 为原厂锐化。`关闭` 不做边缘增强，无论图像设定里的清晰度是多少。`抑制白边` 限制边缘的亮侧过冲，减少白边。`清晰感` 使用更大半径锐化，中间调更有力度。只影响 JPEG。

### Dynamic Range · 动态范围

Keeps more highlight detail: the JPEG is developed with less gain, and the tone curve restores the brightness. Shutter speed and aperture stay the same.
保留更多高光细节：用更低的增益生成 JPEG，再由色调曲线恢复亮度。快门速度和光圈保持不变。

- `DR200` / `DR400` (classic · 经典): develop the JPEG with 1 EV / 2 EV less gain and roll the highlights off over the whole sensor range. DR200 needs ISO 200 or higher; DR400 needs ISO 400 or higher, and acts as DR200 at ISO 200. Below that the setting does nothing. The stock Standard curve is already white at about 2/3 of the sensor range, so on Standard the classic modes recover little (DR200 about +0.14 EV, DR400 about +0.47 EV).
  以低 1 EV / 2 EV 的增益生成 JPEG，在整个传感器范围内压缩高光。DR200 需要 ISO 200 及以上；DR400 需要 ISO 400 及以上，在 ISO 200 时等同 DR200；更低的 ISO 下不起作用。原厂标准曲线在传感器范围约 2/3 处就已经到白，所以在标准模式下经典 DR 收回的高光很少（DR200 约 +0.14 EV，DR400 约 +0.47 EV）。
- `DR200+` / `DR400+`: the same gain and ISO rules, but the highlights are rolled off from a knee on the current tone curve up to the curve's own white, so the recovered range is spread over many more output levels.
  增益和 ISO 规则与经典模式相同，但高光从当前色调曲线上的拐点开始压缩，一直延伸到该曲线自己的白点，收回的高光分布在更多的输出亮度级上。
- `DR100+`: keeps the ISO gain (no ISO requirement) and only reshapes the top of the curve, so whites roll off smoothly instead of clipping.
  保持 ISO 增益不变（没有 ISO 要求），只重塑曲线顶端，让白色平滑过渡而不是直接截断。
- Midtones stay the same in every mode. With a low-contrast curve such as Flat Scan, `DR100+` and `DR200+` make the upper midtones a little brighter than `Off`, because the smooth shoulder replaces that curve's own flat stretch.
  各模式的中间调保持一致。对平坦扫描这类低反差曲线，`DR100+` 和 `DR200+` 会让中高光比 `关闭` 时略亮，因为平滑的肩部取代了该曲线原有的平坦段。
- Dynamic Range can be assigned to Quick Set (`DR`) and AEL Hold + Dial.
  动态范围可以放进 QS（显示为 `DR`）和 AEL 按住 + 转盘。

### DR+ Knee · DR+ 拐点 / DR+ Shoulder · DR+ 肩部 / DR+ Highlight Limit · DR+ 高光上限

These three apply only to `DR100+`, `DR200+` and `DR400+`. They are global: one value for all exposure modes, not saved per custom mode.
这三项只对 `DR100+`、`DR200+`、`DR400+` 生效。它们是全局设置：所有曝光模式共用一个值，不随自定义模式保存。

- **Knee · 拐点**: where the roll-off starts, as a share of the curve's white point. `Auto` is 50 % for DR100+, 45 % for DR200+ and 30 % for DR400+. A lower knee starts compressing earlier and separates highlights more; a higher knee keeps more of the original curve.
  压缩起点，以曲线白点的百分比表示。`自动` 时 DR100+ 为 50%，DR200+ 为 45%，DR400+ 为 30%。拐点越低，压缩开始得越早，高光层次越分明；拐点越高，越多地保留原曲线。
- **Shoulder · 肩部**: the shape of the roll-off. `Even` spreads the highlights evenly and gives the flattest top. `Moderate` is the default. `Soft` keeps highlights brighter and compresses them near the top. `Follow Curve` uses the older shoulder that follows the tone curve's own shape and leaves less room.
  压缩的形状。`均匀` 把高光均匀铺开，顶部最平。`适中` 为默认。`柔和` 让高光更亮，压缩集中在最顶端。`跟随曲线` 使用沿原色调曲线形状的旧版肩部，可用空间较小。
- **Highlight Limit · 高光上限**: makes the curve reach white earlier, by 0 to 1 EV. Use it if the brightest highlights look grey instead of white.
  让曲线提前 0 至 1 EV 到达白点。如果最亮的高光发灰、到不了白，可以调这一项。

### Highlight Protect · 高光保护

`On` lowers the exposure (by up to 3 EV) when the live-view histogram shows the brightest areas going above about 94 %. Because it changes the exposure, it affects both the X3F and the JPEG. The correction freezes while the shutter is half-pressed or AE is locked, and it is off in Movie mode and while Night Vision LV is on. The RGB histogram grid shows when it is acting (section 10).
`开启` 后，当实时取景直方图显示最亮区域超过约 94% 时自动降低曝光（最多 3 EV）。它改变的是曝光，所以 X3F 和 JPEG 都受影响。半按快门或 AE 锁定时修正值保持不变；视频模式和夜视取景开启时不工作。RGB 直方图网格会提示它正在起作用（第 10 节）。

### Extended EXIF · 扩展 EXIF

`On` writes the recipe of each JPEG into its ImageDescription and UserComment, for example `Portra 400 | Portra Endura | 3D Spectral | Eff +0.4 | Grain Auto | …`, and adds the X3 Fill Light value to the maker note. Shots that use only stock settings are left as stock. X3F files are not changed.
`开启` 时，把每张 JPEG 的配方写入 ImageDescription 和 UserComment，例如 `Portra 400 | Portra Endura | 3D Spectral | Eff +0.4 | Grain Auto | …`，并在 MakerNote 中写入 X3 补光数值。只用原厂设置拍的照片保持原样。X3F 文件不变。

---

## 6. Lens & Shutter · 镜头与快门

**Where · 位置**: Shooting 5 › Lens & Shutter · 拍摄第 5 页 › 镜头与快门.

| Setting · 设置 | Options · 选项 | Default · 默认 |
|---|---|---|
| Vignetting · 暗角校正 | Off 关闭 / +1 / +2 / +3 | Off |
| Distortion Correction · 畸变校正 | Off 关闭 / On 开启 | Off |
| Shutter Mode · 快门模式 | Mechanical 机械 / Electronic 电子 | Mechanical |
| Long Exposure NR · 长时间曝光降噪 | Auto 自动 / Off 关闭 | Auto |
| Auto Horizon · 自动水平校正 | Off 关闭 / On 开启 | Off |
| Long Exp Timer · 长曝光计时 | Off 关闭 / 45s / 60s / 90s / 120s / 180s / 240s / 300s / 480s / 600s | Off |

### Vignetting · 暗角校正

Brightens the corners by about +10 %, +20 % or +30 % to correct lens vignetting. The lift is limited so that corners never clip. JPEG only.
把画面四角提亮约 10%、20% 或 30%，用来校正镜头暗角。提亮幅度有上限，四角不会因此过曝。只影响 JPEG。

### Distortion Correction · 畸变校正

Corrects lens distortion with a profile measured for each model, using the camera's hardware warp engine. JPEG only.
使用相机的硬件变形引擎，按各机型单独标定的镜头参数校正畸变。只影响 JPEG。

### Shutter Mode · 快门模式

`Electronic` is a silent rolling shutter: the leaf shutter stays open, there is no sound, and the shutter count does not go up. It adds 1/2500 to 1/8000 s, beyond the stock 1/2000 s limit. A full sensor readout takes about 0.23 s, so fast-moving subjects are skewed. The mechanical shutter is used anyway when the flash fires or when Long Exp Timer is in effect. Switching back to `Mechanical` slows a speed the leaf shutter cannot reach down to its limit. Also on Quick Set (`Shutter`) and AEL Tap Toggle.
`电子` 为静音卷帘快门：镜间快门保持打开，没有声音，快门计数不增加。在原厂 1/2000 秒上限之外增加 1/2500 至 1/8000 秒。整幅读出约需 0.23 秒，快速运动的物体会变形。闪光灯工作或长曝光计时生效时，仍会使用机械快门。切回 `机械` 时，超出镜间快门能力的速度会被调回其上限。也可放进 QS（显示为 `Shutter`）和 AEL 轻按切换。

### Long Exposure NR · 长时间曝光降噪

`Auto` keeps the stock behavior: the camera decides when to shoot a dark frame after a long exposure. `Off` never shoots a dark frame.
`自动` 保持原厂行为，由相机决定长时间曝光后是否拍暗帧。`关闭` 则从不拍暗帧。

### Auto Horizon · 自动水平校正

Reads the level sensor when the shutter fires and rotates the JPEG by up to ±5° to straighten the horizon, in any camera orientation. Very small tilts (under about 0.16°) are left alone, and nothing is done when the camera points steeply up or down.
在快门释放时读取水平传感器，把 JPEG 旋转最多 ±5° 使地平线水平，相机横拍竖拍都适用。很小的倾斜（约 0.16° 以下）不处理；相机大角度仰拍或俯拍时也不处理。

### Long Exp Timer · 长曝光计时

Timed exposures longer than 30 s. In M or S mode (or a custom mode based on them), set the shutter speed to 30", 25", 20" or 15" and press the shutter: the camera exposes for the selected time. This is a timed exposure, not bulb.
用于超过 30 秒的定时曝光。在 M 或 S 模式（或以它们为基础的自定义模式）下，把快门速度设为 30"、25"、20" 或 15"，按下快门，相机按所选时间曝光。这是定时曝光，不是 B 门。

- A bar at the bottom shows `EXP mm:ss/mm:ss  OK:STOP` with progress. DISP hides or shows it.
  底部显示 `EXP mm:ss/mm:ss  OK:STOP` 和进度条，按 DISP 可隐藏或显示。
- OK ends the exposure early; EXIF records the real time.
  按 OK 可提前结束曝光，EXIF 记录实际曝光时间。
- If a dark frame follows, it runs for the same time under `DARK NR` and cannot be stopped.
  如果之后要拍暗帧，暗帧以同样时长进行，显示 `DARK NR`，不能中止。
- Always uses the mechanical shutter. Auto power-off waits until it finishes.
  始终使用机械快门。曝光期间不会自动关机。

---

## 7. Focus Settings · 对焦设定

**Where · 位置**: Shooting 5 › Focus Settings · 拍摄第 5 页 › 对焦设定. The stock AF Limit Mode (AF 极限模式) and Speed Priority AF (速度先决 AF) rows are moved into this screen. AF Limit Mode, stock only on DP3M, is also available on DP1M and DP2M.
原厂的 AF 极限模式和速度先决 AF 两行移到这个画面里。AF 极限模式原本只有 DP3M 有，现在 DP1M 和 DP2M 也能使用。

| Setting · 设置 | Options · 选项 | Default · 默认 |
|---|---|---|
| Focus Ring Control · 对焦环控制 | Standard 标准 / Linear Fast 线性 (快) / Linear Medium 线性 (中) / Linear Fine 线性 (细) | Standard |
| Auto Magnification · 自动放大 | Off 关闭 / 1 sec. 1秒 / 2 sec. 2秒 / 5 sec. 5秒 / Hold 保持 | Off |
| Focus Peaking Mode · 峰值对焦模式 | Always 始终 / MF Only 仅 MF | Always |
| MF Distance / DoF · MF 距离 / 景深 | On 开启 / Off 关闭 | On |
| AF-S Priority · AF-S 优先 | Release 快门释放 / Focus 对焦 | Release |
| Snap Focus · 快照对焦 | Off 关闭 / 1.0m / 1.5m / 2.0m / 2.5m / 3.0m / 5.0m / Hyperfocal 超焦距 / INF 无限远 | Off |
| Focus Bracketing · 对焦包围 | submenu · 子菜单 | — |

### Focus Ring Control · 对焦环控制

`Standard` is the stock speed-sensitive ring. The `Linear` modes move the lens by a fixed amount per ring step, however fast you turn, and stop at the end of the range. `Fast` covers the range in the fewest turns, `Fine` gives the finest control.
`标准` 为原厂的速度感应对焦环。`线性` 模式下，对焦环每转一格镜头移动固定距离，与转动快慢无关，到对焦范围两端自动停止。`快` 用最少的转动走完全程，`细` 调节最精细。

### Auto Magnification · 自动放大

In MF only: turning the focus ring opens the magnified view. It returns to normal after 1, 2 or 5 s without ring movement; with `Hold` it stays magnified until you press OK or half-press the shutter. AF and AF+MF never magnify automatically.
仅在 MF 下生效：转动对焦环时自动打开放大画面。对焦环停止 1、2 或 5 秒后恢复正常；选 `保持` 时一直放大，直到按 OK 或半按快门。AF 和 AF+MF 下不会自动放大。

### Focus Peaking Mode · 峰值对焦模式

`MF Only` hides focus peaking unless the camera is in MF or the magnified view is open. Peaking itself is turned on with a Grid mode (section 10).
`仅 MF` 时，只有在 MF 或放大画面中才显示峰值对焦。峰值对焦本身通过网格模式开启（第 10 节）。

### MF Distance / DoF · MF 距离 / 景深

In MF, shows the focus distance and the depth of field above the MF bar, for example `2.50m [1.80-4.10m]`. It uses the current aperture; units follow Setup 1 › MF Distance Scale Units.
在 MF 下，于 MF 标尺上方显示对焦距离和景深范围，例如 `2.50m [1.80-4.10m]`。按当前光圈计算，单位跟随 设定第 1 页 › 手动聚焦距离尺单位。

### AF-S Priority · AF-S 优先

`Focus`: the shutter fires only after AF has confirmed focus. `Release` is the stock behavior. MF, Snap Focus and focus bracketing ignore it.
`对焦`：只有 AF 合焦后快门才会释放。`快门释放` 为原厂行为。MF、快照对焦和对焦包围不受此限制。

### Snap Focus · 快照对焦

In AF modes, pressing the shutter all the way down in one go sets the lens to the chosen distance and fires at once, without autofocus. A normal half-press still autofocuses. `Hyperfocal` is calculated from the current aperture; `INF` is infinity.
在 AF 模式下，一口气把快门按到底时，镜头直接移到所选距离并立即拍摄，不自动对焦；正常半按仍会自动对焦。`超焦距` 按当前光圈计算；`无限远` 即无穷远。

### Focus Bracketing · 对焦包围

| Row · 行 | Options · 选项 | Default · 默认 |
|---|---|---|
| Start Stack · 开始包围拍摄 | action · 操作 | — |
| Shutter Trigger · 快门触发 | Off 关闭 / Armed 待命 | Off |
| Step Size · 步长 | Fine (0.5x) 细 / Medium (1.0x) 中 / Wide (1.5x) 宽 / Fixed 10p 固定 10 步 | Fine (0.5x) |
| Shots · 张数 | 3 / 5 / 7 / 10 / 15 | 3 |
| Direction · 方向 | Far (+) 远 / Near (-) 近 / Both (+/-) 双向 | Far (+) |

Shoots a series of frames, each focused a little further or nearer, for focus stacking on a computer.
连续拍摄一组对焦位置逐步变化的照片，供电脑做景深合成。

- **Start Stack** returns to live view and starts after about 0.6 s.
  **开始包围拍摄** 会返回实时取景，约 0.6 秒后开始。
- **Shutter Trigger › Armed**: the next full shutter press in live view starts the stack instead of a single shot. It is used once, disarms if you leave live view, and is `Off` after every power-on.
  **快门触发 › 待命**：在实时取景中下一次完全按下快门时开始包围拍摄，而不是拍一张。只生效一次，离开实时取景即取消，每次开机后都是 `关闭`。
- The stack starts at the current focus. `Both` centers it on the current focus. It stops early at the end of the lens range, and the lens returns to the start afterwards. The shutter button or any key aborts it.
  包围从当前对焦位置开始；`双向` 以当前位置为中心。到达镜头对焦范围端点时提前结束，结束后镜头回到起点。按快门或任意键可中止。
- **Step Size**: the step grows with the f-number, so the frames overlap at any aperture. `Fixed 10p` always moves 10 motor steps.
  **步长**：步距随光圈值增大，使任何光圈下相邻照片的清晰范围都有重叠。`固定 10 步` 每次固定移动 10 个马达步。
- Use MF for stacking. Step Size, Shots and Direction are global settings.
  建议在 MF 下使用。步长、张数和方向为全局设置。

---

## 8. Exposure additions · 曝光扩展

### ISO 50

**Where · 位置**: Shooting 1 › ISO Sensitivity (between Auto and ISO 100), and ISO Auto Range › Lower limit · 拍摄第 1 页 › ISO 感光度（在自动和 ISO 100 之间），以及 ISO 自动范围 › 最低限制. *Build option* · *构建选项*.

Unlocks the ISO 50 that the stock firmware has but hides. EXIF records ISO 50. In 1/3 EV steps, Auto ISO goes from 50 straight to 100.
启用原厂固件中存在但被隐藏的 ISO 50，EXIF 记录为 ISO 50。在 1/3 EV 级别下，自动 ISO 从 50 直接跳到 100。

### Slowest Shutter Limit · 最慢快门速度

**Where · 位置**: Shooting 1 › ISO Sensitivity › ISO Auto Range, third row · 拍摄第 1 页 › ISO 感光度 › ISO 自动范围，第 3 行.

Options · 选项: `Auto (1/30s)` 自动 (1/30s) (DP1M) / `Auto (1/50s)` 自动 (1/50s) (DP2M) / `Auto (1/80s)` 自动 (1/80s) (DP3M), `1/15s`, `1/30s`, `1/60s`, `1/125s`, `1/250s`, `1/500s` — Default · 默认: `Auto`.

With Auto ISO in A mode, the camera raises the ISO instead of letting the shutter speed drop below this limit. `Auto` is the stock limit for the model. P mode uses a limit 3 EV faster.
在 A 模式且 ISO 为自动时，相机宁可提高 ISO，也不让快门速度慢于此限制。`自动` 为该机型的原厂限制。P 模式使用快 3 EV 的限制。

### ±5.0 EV exposure compensation · ±5.0 EV 曝光补偿

Exposure compensation reaches −5.0 to +5.0 EV in 1/3 EV steps (stock: ±3.0) in P, A and S modes, and in custom modes based on them. In M the meter still shows ±3.0. Flash metering is limited to ±3.0.
在 P、A、S 模式（及以它们为基础的自定义模式）下，曝光补偿范围扩展到 −5.0 至 +5.0 EV，步长 1/3 EV（原厂为 ±3.0）。M 模式下测光指示仍为 ±3.0。闪光测光仍限制在 ±3.0。

### 5-shot bracketing · 5 张包围曝光

**Where · 位置**: Shooting 1 › Auto Bracketing › Bracketing Order · 拍摄第 1 页 › 自动包围曝光设定 › 包围次序. *Build option* · *构建选项*.

| Order · 次序 | Sequence (in bracketing steps) · 拍摄顺序（以包围级数计） |
|---|---|
| 5-Shot: 0 / - / + · 5 张: 0 / - / + | 0, −2, −1, +1, +2 |
| 5-Shot: - / 0 / + · 5 张: - / 0 / + | −2, −1, 0, +1, +2 |
| 5-Shot: + / 0 / - · 5 张: + / 0 / - | +2, +1, 0, −1, −2 |

### Custom F1 / F2 · 自定义 F1 / F2

Two more custom exposure modes after C1–C3. Press MODE and choose `F1` or `F2`; they can also be picked through the Exposure Mode item on Quick Set. Save the current settings into them with Setup 1 › Custom Mode Setting, which now lists C1, C2, C3, F1 and F2. They work exactly like C1–C3, including the dp2m settings listed in section 15.
在 C1–C3 之后再增加两个自定义曝光模式。按 MODE 选择 `F1` 或 `F2`，也可以通过 QS 的曝光模式项目选择。用 设定第 1 页 › 自定义模式设定 把当前设置存入（列表现在为 C1、C2、C3、F1、F2）。它们与 C1–C3 的用法完全相同，同样保存第 15 节所列的 dp2m 设置。

### OK Shortcut · OK 快速设定

**Where · 位置**: Playback 2 › OK Shortcut · 回放第 2 页 › OK 快速设定.

The factory default is now `Image Magnification` (图像放大). A camera updated from stock firmware keeps its current value until a camera reset.
出厂默认值改为 `图像放大`。从原厂固件升级的相机保留原来的值，执行相机重设后才会变成新默认值。

---

## 9. AEL Custom · AEL 自定义

**Where · 位置**: Shooting 5 › AEL Button Settings › `Custom` · 拍摄第 5 页 › AEL按键设定 › `自定义`. Choosing Custom opens the AEL Custom screen · 选择自定义后打开 AEL 自定义画面.

With Custom selected, the AEL button no longer locks exposure. Instead, in live view:
选择自定义后，AEL 键不再锁定曝光，而是在实时取景中：

- **Tap Toggle · 轻按切换** — tap AEL to step the assigned item to its next value (two-value items simply toggle). Default: Shutter Mode.
  轻按 AEL，把指定项目切到下一个值（只有两个值的项目即开关切换）。默认：快门模式。
  Assignable: Off, Shutter Mode, Match LV Mask, Film Engine, Distortion Correction, Auto Horizon, Highlight Protect, Long Exposure NR, Focus Peaking Mode, MF Distance / DoF, AF-S Priority, Outer Frame, LCD Wake Delay.
  可指定：关闭、快门模式、匹配取景遮罩、胶片引擎、畸变校正、自动水平校正、高光保护、长时间曝光降噪、峰值对焦模式、MF 距离 / 景深、AF-S 优先、外框、LCD 唤醒延迟。
- **Hold + Dial · 按住 + 转盘** — hold AEL and turn the command dial to change the assigned item. Releasing AEL without turning counts as a tap. Default: ISO Sensitivity.
  按住 AEL 并转动指令拨盘，调整指定项目。按住后不转动直接松开，算作一次轻按。默认：ISO 感光度。
  Assignable: Off; the stock Quick Set items (ISO Sensitivity, Bracketing Amount, AE Metering Mode, Drive Mode, Flash Mode, White Balance, Image Quality, Image Size, Color Mode, Contrast, Sharpness, Saturation, Exposure Mode, Flash Exposure Compensation); Color Effect, Print Paper, Film Grain, Halation, X3 Fill Light, Grid Segment Display, Highlight Diffusion, Quartz Date, Dynamic Range, Long Exp Timer, Night Vision LV.
  可指定：关闭；原厂 QS 的全部项目（ISO 感光度、包围总值、AE 测光模式、驱动模式、闪灯模式、白平衡、图像质素、图像容量、色彩模式、对比度、清晰度、饱和度、曝光模式、闪灯曝光补偿）；色彩效果、相纸、胶片颗粒、光晕、X3 补光、网格画面显示、高光柔化、日期印记、动态范围、长曝光计时、夜视取景。

Each change shows `<item>: <value>` near the top of the screen for 1.4 s. When favorite color modes exist, Color Mode cycles only through the favorites.
每次改动都会在屏幕上方显示 `<项目>: <值>` 1.4 秒。设有收藏的色彩模式时，色彩模式只在收藏之间循环。

---

## 10. Grids and HUD · 网格与取景辅助

**Where · 位置**: Shooting 4 › Grid Segment Display · 拍摄第 4 页 › 网格画面显示. Also on Quick Set (`Grid`) and AEL Hold + Dial · 也可在 QS（显示为 `Grid`）和 AEL 按住 + 转盘中调整. Default · 默认: `Off`. Each added mode is a *build option* · 每个新增模式都是*构建选项*.

| Mode · 模式 | Shows · 显示内容 |
|---|---|
| Electronic Level · 电子水平仪 | A level line in the center, green when level; switches to a vertical style when shooting upright · 中央水平线，水平时变绿；竖拍时自动切换为竖向样式 |
| 21:9 XPan + Level · 21:9 XPan + 水平仪 | 21:9 frame mask + level · 21:9 遮罩 + 水平仪 |
| 16:9 Cinema + Level · 16:9 电影 + 水平仪 | 16:9 frame mask + level · 16:9 遮罩 + 水平仪 |
| 1:1 Square + Level · 1:1 方形 + 水平仪 | 1:1 frame mask + level · 1:1 遮罩 + 水平仪 |
| Focus Peaking · 峰值对焦 | Highlights in-focus edges · 高亮合焦边缘 |
| Peaking + Level · 峰值对焦 + 水平仪 | Peaking + level · 峰值对焦 + 水平仪 |
| Zebra Pattern · 斑马纹 | Stripes over bright areas (level and color in Live View, section 11) · 在过亮区域显示条纹（阈值和颜色见第 11 节） |
| RGB Hist + Level · RGB 直方图 + 水平仪 | RGB histogram at the lower right; a red bar marks clipping, and its frame changes color while Highlight Protect is lowering the exposure · 右下角 RGB 直方图；红条表示溢出，高光保护正在降曝光时边框变色 |
| 7:6 + Level · 7:6 + 水平仪 | 7:6 frame mask + level · 7:6 遮罩 + 水平仪 |
| 4:3 + Level · 4:3 + 水平仪 | 4:3 frame mask + level · 4:3 遮罩 + 水平仪 |
| False Color (IRE) · 伪色 (IRE) | Exposure zones in color: purple 0–3 %, blue 3–11 %, green 39–45 % (18 % grey), pink 55–64 %, yellow 89–97 %, red 97–100 % · 按曝光区间着色：紫 0–3%，蓝 3–11%，绿 39–45%（18% 灰），粉 55–64%，黄 89–97%，红 97–100% |
| A Size + Level · A 纸比例 + 水平仪 | √2:1 paper frame mask + level · √2:1 纸张比例遮罩 + 水平仪 |
| Diagonal · 对角线 | Corner-to-corner lines · 两条对角线 |
| Luma Waveform + Level · 亮度波形 + 水平仪 | Luminance waveform at the lower right; its frame turns red on clipping and amber while Highlight Protect is lowering the exposure · 右下角亮度波形；溢出时边框变红，高光保护正在降曝光时边框变为琥珀色 |

Frame masks only mark the frame in live view. To crop the saved JPEG to the same shape, turn on Match LV Mask (section 11). Nothing is drawn while the LCD is switched off with DISP.
宽高比遮罩只在实时取景中标出画框。要把保存的 JPEG 裁成同样的比例，请开启匹配取景遮罩（第 11 节）。用 DISP 关闭液晶屏时不绘制任何辅助显示。

---

## 11. Live View · 实时取景

**Where · 位置**: Setup 1 › Live View · 设定第 1 页 › 实时取景.

| Setting · 设置 | Options · 选项 | Default · 默认 |
|---|---|---|
| Outer Frame · 外框 | Semi-transparent 半透明 / Black 黑色 | Semi-transparent |
| Match LV Mask · 匹配取景遮罩 | Off 关闭 / On 开启 | Off |
| Zebra Pattern Level · 斑马纹阈值 | 95% IRE / 90% IRE / 100% IRE / Dual 双重 / 70% IRE | 95% IRE |
| Zebra Pattern Color · 斑马纹颜色 | Orange 橙色 / Red 红色 / Yellow 黄色 / White 白色 | Orange |
| Focus Peaking Level · 峰值对焦强度 | Medium 中 / High 高 / Low 低 / Auto 自动 | Medium |
| Focus Peaking Color · 峰值对焦颜色 | Red 红色 / Yellow 黄色 / White 白色 / Black 黑色 | Red |
| Center Mark · 中心标记 | Off 关闭 / Dot 点 / Cross 十字 | Off |
| Night Vision LV · 夜视取景 | Off 关闭 / +2 EV / +4 EV / Astro 3fps 星空 3fps | Off |
| LCD Wake Delay · LCD 唤醒延迟 | 3 sec. 3秒 / 0 sec. 0秒 | 3 sec. |

- **Outer Frame · 外框**: how the area outside a frame mask is drawn.
  宽高比遮罩以外区域的显示方式。
- **Match LV Mask · 匹配取景遮罩**: `On` crops the JPEG to the frame mask in use (21:9, 16:9, 1:1, 7:6, 4:3 or A Size) and updates its EXIF size; the review image gets the same borders. The X3F is never cropped. With any other grid nothing is cropped. Quick Set shows it as `LV Mask`.
  `开启` 时，按当前使用的遮罩（21:9、16:9、1:1、7:6、4:3 或 A 纸比例）裁切 JPEG，并同步更新 EXIF 中的尺寸；拍后回看也带同样的黑边。X3F 始终不裁切。选其他网格时不裁切。QS 中显示为 `LV Mask`。
- **Zebra Pattern Level · 斑马纹阈值**: `Dual` marks highlights above the threshold in the chosen color and deep shadows in light blue. `70% IRE` marks only the 64–76 % band, for skin tones.
  `双重` 同时用所选颜色标出超过阈值的高光，并用浅蓝色标出深暗部。`70% IRE` 只标出 64–76% 的亮度区间，用于检查肤色。
- **Focus Peaking Level · 峰值对焦强度**: `High` is the most sensitive. `Auto` uses High in the magnified view and Medium otherwise.
  `高` 最灵敏。`自动` 在放大画面中用高，其他情况用中。
- **Center Mark · 中心标记**: a dot or cross in the center, shown over every grid mode, including Off.
  在画面中心显示点或十字，叠加在所有网格模式上（网格关闭时也显示）。
- **Night Vision LV · 夜视取景**: brightens live view for framing and focusing in the dark. It does not change the photo. `Astro 3fps` also lengthens each live-view frame to about 1/3 s, for focusing on stars. Highlight Protect pauses while it is on.
  提亮实时取景画面，方便在暗处构图和对焦，不影响拍出的照片。`星空 3fps` 还会把每帧取景曝光延长到约 1/3 秒，便于对星点对焦。开启时高光保护暂停工作。
- **LCD Wake Delay · LCD 唤醒延迟**: when the LCD is switched off with DISP, `0 sec.` stops the shutter button, dials, D-pad and focus ring from waking it for 3 s. DISP, MENU, PLAY, QS and AEL still turn it on.
  用 DISP 关闭液晶屏后，选 `0秒` 时，快门键、拨盘、方向键和对焦环不再让屏幕临时亮起 3 秒；DISP、MENU、PLAY、QS 和 AEL 仍会点亮屏幕。

---

## 12. Quick Set · QS 快速设定

dp2m adds two banks, QS3 and QS4, to the stock QS1 and QS2.
dp2m 在原厂 QS1、QS2 之外增加了 QS3、QS4 两组。

- **Use · 使用**: press QS to open it, and press QS again to go QS1 → QS2 → QS3 → QS4 → QS1. The bank colors are blue, orange, green and red. Pick a slot with the D-pad, turn the dial to change the value (it applies at once), and press OK to close.
  按 QS 打开，再按 QS 按 QS1 → QS2 → QS3 → QS4 → QS1 循环切换。四组颜色依次为蓝、橙、绿、红。用方向键选槽位，转动拨盘改值（立即生效），按 OK 关闭。
- **Customize · 自定义**: Setup 1 › Custom QS · 设定第 1 页 › 自定义 QS. Choose the bank with left/right or the dial, press OK, choose Up / Left / Right / Down Key, press OK, pick the item and press OK.
  用左右键或拨盘选组，按 OK；选择向上键 / 向左键 / 向右键 / 向下键，按 OK；选择项目后按 OK。
- **Added items · 新增项目** (QS label in brackets · 括号内为 QS 显示名): Color Effect (`CFX`), Print Paper, Film Engine, Film Grain, Halation, X3 Fill Light, Grid Segment Display (`Grid`), Match LV Mask (`LV Mask`), Highlight Diffusion (`Diffusion`), Quartz Date (`Date`), Shutter Mode (`Shutter`), Dynamic Range (`DR`). The Print Paper item follows the color mode and becomes Darkroom Paper, LUT Slot or DuoTone Palette.
  新增项目（括号内为 QS 显示名）：色彩效果（`CFX`）、相纸、胶片引擎、胶片颗粒、光晕、X3 补光、网格画面显示（`Grid`）、匹配取景遮罩（`LV Mask`）、高光柔化（`Diffusion`）、日期印记（`Date`）、快门模式（`Shutter`）、动态范围（`DR`）。相纸项目随色彩模式变为暗房相纸、LUT 槽位或双色调色板。
- **QS3 / QS4 defaults · QS3 / QS4 默认**:

  | Bank · 组 | Up · 上 | Left · 左 | Right · 右 | Down · 下 |
  |---|---|---|---|---|
  | QS3 | Color Effect | Print Paper | Grid | Film Grain |
  | QS4 | Halation | X3 Fill Light | Film Engine | Match LV Mask |

- **Preview while dialing · 转盘预览**: while you turn the dial on an item you can judge on screen (White Balance, Color Mode, Contrast, Sharpness, Saturation, Grid, Paper, Color Effect), the four-slot panel hides so the picture is visible. A thin guide stays at the right edge and the value at the bottom. Color Effect shows a slider, and Grid shows the overlay live. The panel comes back 1.8 s after the dial stops, or at once on a D-pad press.
  调整可以在画面上直接判断效果的项目（白平衡、色彩模式、对比度、清晰度、饱和度、网格、相纸、色彩效果）时，四槽面板会隐藏，露出取景画面，只在右边缘保留细条指引、在底部显示数值。色彩效果显示滑块，网格实时显示叠加效果。停止转动 1.8 秒后面板恢复，按方向键则立即恢复。
- With 简体中文, QS also shows the focused item and value as text (section 14, QS Caption).
  相机语言为简体中文时，QS 还会以文字显示当前项目和值（见第 14 节 QS 说明位置）。

---

## 13. Setup pages · 设定菜单

### Color Modes · 色彩模式列表 (Setup 1 · 设定第 1 页)

Lists every color mode. OK cycles each one `On` (开启) → `Favorite` (收藏) → `Off` (关闭).
列出所有色彩模式，按 OK 在 `开启` → `收藏` → `关闭` 之间循环。

- `Off` hides the mode from the Color Mode menu and from Quick Set. Standard cannot be turned off (only On ↔ Favorite). Hiding the mode in use switches to Standard.
  `关闭` 会把该模式从色彩模式菜单和 QS 中隐藏。标准模式不能关闭（只能在开启和收藏之间切换）。隐藏正在使用的模式时会切换到标准。
- Favorites (up to 32) are listed first in the Color Mode menu, in the order you set. While any favorite exists, the dial on Quick Set and AEL Hold + Dial cycles only the favorites plus the mode in use.
  收藏的模式（最多 32 个）按你设定的顺序排在色彩模式菜单最前面。只要设有收藏，QS 和 AEL 按住 + 转盘的拨盘就只在收藏和当前模式之间循环。
- Reorder or remove favorites in Setup 4 › Other Settings › Favorite Color Modes (section 14).
  在 设定第 4 页 › 其他设置 › 收藏管理 中调整顺序或取消收藏（第 14 节）。

Default · 默认: all `On`, no favorites · 全部开启，无收藏.

### USB Mode · USB 模式 (Setup 1 · 设定第 1 页)

`MSC` / `PTP` / `EOS` — Default · 默认: `MSC`.

- `MSC`: the camera appears as a card reader (stock behavior, with protocol fixes).
  相机作为读卡器出现（原厂行为，修正了若干协议问题）。
- `PTP`: the camera appears as a standard PTP camera for photo import apps. It sees every DCF folder and supports SDXC capacities. Firmware can also be updated over USB with `dp2m cam flash`.
  相机作为标准 PTP 相机出现，供照片导入软件使用，可访问所有 DCF 文件夹，支持 SDXC 容量。在此模式下也可以用 `dp2m cam flash` 通过 USB 更新固件。
- `EOS`: the camera presents itself as a Canon EOS body for tethering: live view, remote capture and image transfer. It is tested with `dp2m cam`; other tethering apps are not guaranteed. *Build option*: without it the menu offers MSC and PTP only.
  相机模拟为佳能 EOS 机身用于联机拍摄：实时取景、远程拍摄和传图。已用 `dp2m cam` 测试，其他联机软件不保证兼容。*构建选项*：去掉后菜单只有 MSC 和 PTP。

### Pocket Lock · 防误触锁定 (Setup 2 · 设定第 2 页)

`Off` / `AEL + Power` (AEL + 电源键) — Default · 默认: `Off`.

With `AEL + Power`, the camera only starts if AEL is held while pressing the power button. Otherwise the green lamp blinks twice and the camera switches itself off again, so it cannot switch on by accident in a bag. Starting with PLAY held (playback) is never locked. To turn the lock off, start with AEL + power or with PLAY and set it back to `Off`.
选 `AEL + 电源键` 时，必须按住 AEL 再按电源键才能开机；否则绿灯闪两下后相机自动关机，防止在包里被误开。按住 PLAY 开机（进入回放）不受限制。要解除锁定，用 AEL + 电源键或 PLAY 开机后改回 `关闭`。

### Sound Settings and Quartz Date · 声音设定与日期印记 (Setup 3 · 设定第 3 页)

Sound Settings (声音设定) moves here and replaces the Video Mode row. Quartz Date sits under Date / Time.
声音设定移到这一页，取代了视频模式这一行。日期印记位于日期 / 时间设定下方。

**Quartz Date · 日期印记**: `Off` 关闭 / `'YY MM DD` / `YYYY MM DD` / `MM DD 'YY` / `DD MM 'YY` — Default · 默认: `Off`.

Prints the date in the lower-right corner of the JPEG in orange seven-segment digits, like a film camera's date back. It follows the crop of Match LV Mask. JPEG only; not printed with Raw Negative. Also on Quick Set (`Date`).
在 JPEG 右下角用橙色七段数码字体压印日期，模拟胶片相机的日期后背；开启匹配取景遮罩时按裁切后的画面定位。只作用于 JPEG，原始负片下不打印。也可放进 QS（显示为 `Date`）。

### Service items · 服务项目 (Setup 4 · 设定第 4 页)

Three hidden stock functions are shown on Setup 4, each `On` / `Off`, default `Off`.
原厂隐藏的三个功能显示在设定第 4 页，均为开启 / 关闭，默认关闭。

- **Imager Temperature Display · 传感器温度显示**: shows the image sensor temperature.
  显示图像传感器温度。
- **Display Shutter Count · 快门累计次数显示**: shows the real shutter count.
  显示真实的快门次数。
- **Save screenshot(AEL Key) · AEL 键保存截图**: each AEL press saves the screen's menu and display layer (not the live picture) as a 640 × 480 BMP named `YYYY-MM-DD_HH_MM_SS.bmp` in the SD card root.
  每按一次 AEL，把屏幕上的菜单和显示层（不含实时画面）保存为 640 × 480 的 BMP，文件名为 `YYYY-MM-DD_HH_MM_SS.bmp`，存于存储卡根目录。

---

## 14. Other Settings · 其他设置

**Where · 位置**: Setup 4 › Other Settings · 设定第 4 页 › 其他设置.

### QS Caption · QS 说明位置

`Below Cross` 十字下方 / `Lower Left` 左下角 / `Upper Left` 左上角 — Default · 默认: `Below Cross`.

Only with the camera language set to 简体中文: Quick Set shows `<item>: <value>` in Chinese for the focused slot, also while you turn the dial. `Below Cross` draws one line under the slot cross; `Lower Left` and `Upper Left` draw item and value in a box in that corner. Other languages keep the icon-only stock QS.
仅在相机语言为简体中文时有效：QS 以中文显示当前槽位的 `<项目>: <值>`，转动拨盘时也会显示。`十字下方` 在槽位十字下方显示一行；`左下角` 和 `左上角` 在对应角落的框内分两行显示项目和值。其他语言保持原厂的纯图标 QS。

### DOOM

Starts DOOM. It needs `DOOM.BIN` and a WAD file on the SD card; see the README. *Build option*.
启动 DOOM。需要存储卡上有 `DOOM.BIN` 和 WAD 文件，详见 README。*构建选项*。

### Import .cube LUT · 导入 .cube LUT

Turns a `.cube` file in the SD card root into one of the `LUT1.BIN`…`LUT8.BIN` slots, without a computer.
不用电脑，直接把存储卡根目录下的 `.cube` 文件转换为 `LUT1.BIN`…`LUT8.BIN` 中的一个槽位。

1. Copy the `.cube` file to the SD card root. 把 `.cube` 文件复制到存储卡根目录。
2. Open Import .cube LUT. Up to 48 files are listed, 6 per page. 打开导入 .cube LUT，最多列出 48 个文件，每页 6 个。
3. Choose a file and press OK, then choose the slot `LUT1.BIN`…`LUT8.BIN` and press OK. 选择文件按 OK，再选择槽位 `LUT1.BIN`…`LUT8.BIN` 按 OK。
4. `Converting...` (正在转换...) is shown, then `Saved to LUTn.BIN` (已保存到). Any key returns to the list. 显示正在转换，完成后显示已保存到，按任意键返回列表。
5. To use it: Color Mode › SD Custom LUT, Film page › LUT Slot, and **Film Engine › 3D Spectral (Slow)**. 使用方法：色彩模式选 SD 卡自定义 LUT，胶片页选 LUT 槽位，并把**胶片引擎设为 3D 光谱 (慢速)**。

- 3D cubes up to 65³ are accepted; 1D LUTs are rejected. The result is practically the same as `dp2m lut` on a computer (at most a 1-step difference in a few values).
  接受最大 65³ 的 3D LUT，拒绝 1D LUT。转换结果与电脑上的 `dp2m lut` 基本相同（个别数值最多相差 1 级）。
- Errors write nothing · 出错时不写入任何文件: `Not a valid 3D .cube file` (无效的 3D .cube 文件), `LUT too large (max 65^3)` (LUT 过大), `Out of memory` (内存不足), `SD card read error` (SD 卡读取失败), `SD card write error` (SD 卡写入失败). With no `.cube` file, `No .cube files in the SD card root` (SD 卡根目录没有 .cube 文件) is shown.
- A file name with characters outside Shift-JIS, such as most Chinese names, is listed by its short 8.3 name (for example `MYLUT~1.CUB`).
  含有 Shift-JIS 以外字符的文件名（例如大多数中文文件名）以 8.3 短文件名列出（例如 `MYLUT~1.CUB`）。

### Favorite Color Modes · 收藏管理

Lists your favorite color modes in order. Press OK on one to choose `Move` (移动) or `Remove` (取消收藏). With Move, Up / Down carries the mode to its new place, and any other key drops it there. Mark favorites in Setup 1 › Color Modes; with none, the screen shows `Set Favorite in Color Modes` (请在“色彩模式列表”中设为收藏).
按顺序列出收藏的色彩模式。在某个模式上按 OK，选择 `移动` 或 `取消收藏`。选移动后用上 / 下键把它移到新位置，按其他任意键放下。收藏在 设定第 1 页 › 色彩模式列表 中设置；没有收藏时，画面显示 `请在“色彩模式列表”中设为收藏`。

---

## 15. What custom modes save · 自定义模式保存的内容

C1, C2, C3, F1 and F2 save the stock shooting settings plus these dp2m settings. Leaving the custom mode restores your previous settings.
C1、C2、C3、F1、F2 除原厂拍摄设置外，还保存以下 dp2m 设置；离开自定义模式时恢复之前的设置。

| Saved per custom mode · 随自定义模式保存 | Global · 全局 |
|---|---|
| Film page (paper, engine, grain, diffusion, halation, fill light) · 胶片页全部项目<br>Color Effect · 色彩效果<br>Image Processing: NR, sharpness, Dynamic Range, Highlight Protect, Extended EXIF · 图像处理：降噪、锐化、动态范围、高光保护、扩展 EXIF<br>Lens & Shutter (all six) · 镜头与快门（全部 6 项）<br>Focus Ring Control, Auto Magnification, Focus Peaking Mode, MF Distance / DoF, AF-S Priority, Snap Focus · 对焦环控制、自动放大、峰值对焦模式、MF 距离 / 景深、AF-S 优先、快照对焦<br>Slowest Shutter Limit · 最慢快门速度<br>Match LV Mask · 匹配取景遮罩<br>Quartz Date · 日期印记 | DR+ Knee / Shoulder / Highlight Limit · DR+ 拐点 / 肩部 / 高光上限<br>Focus Bracketing · 对焦包围<br>Live View screen (except Match LV Mask) · 实时取景画面（匹配取景遮罩除外）<br>Color Modes and favorites · 色彩模式列表与收藏<br>Quick Set banks · QS 各组<br>AEL Custom · AEL 自定义<br>USB Mode, Pocket Lock, QS Caption · USB 模式、防误触锁定、QS 说明位置 |

---

## 16. Language and recovery · 语言与恢复

**Language · 语言** — With 简体中文 (stock language 7), the dp2m menus are in Chinese. Film names, paper brands, file names, numbers, QS and on-screen label icons, and EXIF stay in English. Every other language shows the dp2m menus in English, and stock labels that a language leaves blank fall back to English.
相机语言为简体中文（原厂语言 7）时，dp2m 菜单显示中文；胶片名、相纸品牌、文件名、数字、QS 和屏幕上的标签图标以及 EXIF 仍为英文。其他语言下 dp2m 菜单显示英文；某语言原厂留空的菜单名会回退为英文。

**Recovery · 恢复** — Hold PLAY while turning the camera on to start straight into playback, then use MENU › Setup › Firmware Update (韧体更新) or Camera reset (相机重设). This also bypasses Pocket Lock.
按住 PLAY 开机，相机直接进入回放；然后可以使用 MENU › 设定 › 韧体更新 或 相机重设。这样开机也不受防误触锁定限制。

**Firmware update · 固件更新** — At the end of the update the camera switches itself off with all lamps dark. This is normal: turn it on again by hand.
固件更新结束时，相机会自行关机，所有指示灯熄灭。这是正常现象，请手动重新开机。
