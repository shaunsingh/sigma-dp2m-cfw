//! Simplified Chinese (stock UI language 7) for the dp2m menu strings, keyed by the English text.
//!
//! Terms follow the stock DP Merrill zh-CN table (设定, 自定义, 清晰度, 秒, 快门释放, ...). Film stocks,
//! paper brands, file names and plain numbers/units have no entry and stay English. QS/OSD label icons
//! and EXIF/MakerNote text always use the English pool.

pub const ZH_HANS: &[(&str, &str)] = &[
    // color modes (stock: "FOV蓝色经典", "黑白")
    ("FOV Classic Yellow", "FOV黄色经典"),
    ("Cinema", "电影"),
    ("Sunset Red", "日落红"),
    ("Forest Green", "森林绿"),
    ("Teal & Orange", "青橙"),
    ("Powder Blue", "粉蓝"),
    ("Warm Gold", "暖金"),
    ("Rich", "浓郁"),
    ("Calm", "柔和"),
    ("709 Look", "709 风格"),
    ("DuoTone", "双色调"),
    ("True Mono", "纯黑白"),
    ("Mono Yellow #8", "黑白 黄滤镜 #8"),
    ("Mono Orange #21", "黑白 橙滤镜 #21"),
    ("Mono Red #25", "黑白 红滤镜 #25"),
    ("Mono Green #11", "黑白 绿滤镜 #11"),
    ("SD Custom LUT", "SD 卡自定义 LUT"),
    // grid / HUD modes
    ("Electronic Level", "电子水平仪"),
    ("21:9 XPan + Level", "21:9 XPan + 水平仪"),
    ("16:9 Cinema + Level", "16:9 电影 + 水平仪"),
    ("1:1 Square + Level", "1:1 方形 + 水平仪"),
    ("Focus Peaking", "峰值对焦"),
    ("Peaking + Level", "峰值对焦 + 水平仪"),
    ("Zebra Pattern", "斑马纹"),
    ("RGB Hist + Level", "RGB 直方图 + 水平仪"),
    ("7:6 + Level", "7:6 + 水平仪"),
    ("4:3 + Level", "4:3 + 水平仪"),
    ("False Color (IRE)", "伪色 (IRE)"),
    ("A Size + Level", "A 纸比例 + 水平仪"),
    ("Diagonal", "对角线"),
    ("Luma Waveform + Level", "亮度波形 + 水平仪"),
    // print / darkroom paper ("Auto: <paper>" is derived in `zh_hans`)
    ("Print Paper", "相纸"),
    ("Darkroom Paper", "暗房相纸"),
    ("LUT Slot", "LUT 槽位"),
    ("DuoTone Palette", "双色调色板"),
    ("Paper Auto", "自动相纸"),
    ("Flat Scan", "平坦扫描"),
    ("Raw Negative", "原始负片"),
    ("Neutral Fiber", "中性纤维相纸"),
    ("Selenium Tone", "硒调色"),
    ("Warmtone Fiber", "暖调纤维相纸"),
    ("Platinum Cool", "冷调铂金"),
    ("Grade 4 Punch", "4 号硬调"),
    ("Grade 1 Soft", "1 号软调"),
    ("Split Sepia", "分离褐调"),
    ("Lith Print", "Lith 印相"),
    ("#1 Navy/Orange", "#1 藏青/橙"),
    ("#2 Forest/Amber", "#2 森林绿/琥珀"),
    ("#3 Violet/Yellow", "#3 紫/黄"),
    ("#4 Teal/Yellow", "#4 青/黄"),
    ("#5 Teal/Mint", "#5 青/薄荷绿"),
    ("#6 Crimson/Aqua", "#6 绯红/水蓝"),
    ("#8 Cyanotype", "#8 蓝晒"),
    ("#9 Midnight/Pink", "#9 午夜蓝/粉"),
    // Film page & capture
    ("Film Engine", "胶片引擎"),
    ("HW (Fast)", "硬件 (快速)"),
    ("3D Spectral (Slow)", "3D 光谱 (慢速)"),
    ("Film Grain", "胶片颗粒"),
    ("Halation", "光晕"),
    ("Highlight Diffusion", "高光柔化"),
    ("X3 Fill Light", "X3 补光"),
    ("Color Effect", "色彩效果"),
    // "$" is the slider font's "±" (style 0x1004); menu, QS caption & AEL toast text need the real glyph
    ("$0.0", "±0.0"),
    ("Slowest Shutter Limit", "最慢快门速度"),
    ("Auto (1/30s)", "自动 (1/30s)"),
    ("Auto (1/50s)", "自动 (1/50s)"),
    ("Auto (1/80s)", "自动 (1/80s)"),
    ("Low", "低"),
    ("Medium", "中"),
    ("High", "高"),
    ("Red", "红色"),
    ("Yellow", "黄色"),
    ("White", "白色"),
    ("Black", "黑色"),
    ("Orange", "橙色"),
    // Image Processing
    ("Image Processing", "图像处理"),
    ("Chroma NR", "色度降噪"),
    ("Luma NR", "亮度降噪"),
    ("Sharpness Mode", "锐化模式"),
    ("Dynamic Range", "动态范围"),
    ("DR+ Knee", "DR+ 拐点"),
    ("DR+ Shoulder", "DR+ 肩部"),
    ("DR+ Highlight Limit", "DR+ 高光上限"),
    ("Even", "均匀"),
    ("Moderate", "适中"),
    ("Soft", "柔和"),
    ("Follow Curve", "跟随曲线"),
    ("Highlight Protect", "高光保护"),
    ("Extended EXIF", "扩展 EXIF"),
    ("Standard", "标准"),
    ("Anti-Halo", "抑制白边"),
    ("Clarity", "清晰感"),
    // Lens & Shutter
    ("Lens & Shutter", "镜头与快门"),
    ("Vignetting", "暗角校正"),
    ("Distortion Correction", "畸变校正"),
    ("Mechanical", "机械"),
    ("Electronic", "电子"),
    ("Long Exposure NR", "长时间曝光降噪"),
    ("Auto Horizon", "自动水平校正"),
    ("Long Exp Timer", "长曝光计时"),
    // Focus Settings & Focus Bracketing
    ("Focus Settings", "对焦设定"),
    ("Focus Ring Control", "对焦环控制"),
    ("Linear Fast", "线性 (快)"),
    ("Linear Medium", "线性 (中)"),
    ("Linear Fine", "线性 (细)"),
    ("Auto Magnification", "自动放大"),
    ("1 sec.", "1秒"),
    ("2 sec.", "2秒"),
    ("5 sec.", "5秒"),
    ("Hold", "保持"),
    ("Focus Peaking Mode", "峰值对焦模式"),
    ("Always", "始终"),
    ("MF Only", "仅 MF"),
    ("MF Distance / DoF", "MF 距离 / 景深"),
    ("AF-S Priority", "AF-S 优先"),
    ("Release", "快门释放"),
    ("Focus", "对焦"),
    ("Snap Focus", "快照对焦"),
    ("Hyperfocal", "超焦距"),
    ("INF", "无限远"),
    ("Focus Bracketing", "对焦包围"),
    ("Start Stack", "开始包围拍摄"),
    ("Shutter Trigger", "快门触发"),
    ("Armed", "待命"),
    ("Step Size", "步长"),
    ("Fine (0.5x)", "细 (0.5x)"),
    ("Medium (1.0x)", "中 (1.0x)"),
    ("Wide (1.5x)", "宽 (1.5x)"),
    ("Fixed 10p", "固定 10 步"),
    ("Shots", "张数"),
    ("Direction", "方向"),
    ("Far (+)", "远 (+)"),
    ("Near (-)", "近 (-)"),
    ("Both (+/-)", "双向 (+/-)"),
    // Live View
    ("Live View", "实时取景"),
    ("Outer Frame", "外框"),
    ("Semi-transparent", "半透明"),
    ("Match LV Mask", "匹配取景遮罩"),
    ("Zebra Pattern Level", "斑马纹阈值"),
    ("Dual", "双重"),
    ("Zebra Pattern Color", "斑马纹颜色"),
    ("Focus Peaking Level", "峰值对焦强度"),
    ("Focus Peaking Color", "峰值对焦颜色"),
    ("Center Mark", "中心标记"),
    ("Dot", "点"),
    ("Cross", "十字"),
    ("Night Vision LV", "夜视取景"),
    ("Astro 3fps", "星空 3fps"),
    ("LCD Wake Delay", "LCD 唤醒延迟"),
    ("3 sec.", "3秒"),
    ("0 sec.", "0秒"),
    // Setup, custom modes, AEL
    ("Color Modes", "色彩模式列表"),
    ("Pocket Lock", "防误触锁定"),
    ("Other Settings", "其他设置"),
    ("QS Caption", "QS 说明位置"),
    ("Below Cross", "十字下方"),
    ("Lower Left", "左下角"),
    ("Upper Left", "左上角"),
    ("AEL + Power", "AEL + 电源键"),
    ("Quartz Date", "日期印记"),
    ("5-Shot: 0 / - / +", "5 张: 0 / - / +"),
    ("5-Shot: - / 0 / +", "5 张: - / 0 / +"),
    ("5-Shot: + / 0 / -", "5 张: + / 0 / -"),
    ("AEL Custom", "AEL 自定义"),
    ("Tap Toggle", "轻按切换"),
    ("Hold + Dial", "按住 + 转盘"),
    ("Custom", "自定义"),
    ("Custom F1", "自定义 F1"),
    ("Custom F2", "自定义 F2"),
    // SD .cube import (Setup P4 > Other Settings)
    ("Import .cube LUT", "导入 .cube LUT"),
    ("Saved to", "已保存到"),
    ("Not a valid 3D .cube file", "无效的 3D .cube 文件"),
    ("LUT too large (max 65^3)", "LUT 过大 (最大 65^3)"),
    ("Out of memory", "内存不足"),
    ("SD card read error", "SD 卡读取失败"),
    ("SD card write error", "SD 卡写入失败"),
    ("No .cube files in the SD card root", "SD 卡根目录没有 .cube 文件"),
    ("Converting...", "正在转换..."),
    // favorite color modes (Setup P1 > Color Modes, Setup P4 > Other Settings)
    ("Favorite Color Modes", "收藏管理"),
    ("Favorite", "收藏"),
    ("Move", "移动"),
    ("Remove", "取消收藏"),
    ("No favorite color modes", "没有收藏的色彩模式"),
    ("Set Favorite in Color Modes", "请在“色彩模式列表”中设为收藏"),
];

/// Stock sids on dp2m menus whose stock zh-CN text is `" "` (factory rows) or untranslated English.
pub const ZH_HANS_STOCK: &[(u32, &str)] = &[
    (319, "USB 模式"),
    (463, "传感器温度显示"),
    (465, "快门模式"),
    (507, "AEL 键保存截图"),
    (508, "快门累计次数显示"),
];

/// Simplified Chinese for one dp2m string, or `None` to keep the English text.
pub fn zh_hans(en: &str) -> Option<String> {
    if let Some(&(_, zh)) = ZH_HANS.iter().find(|&&(k, _)| k == en) {
        return Some(zh.to_owned());
    }
    let paper = en.strip_prefix("Auto: ")?;
    Some(format!("自动: {}", zh_hans(paper).as_deref().unwrap_or(paper)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_unique_and_values_plain_utf8() {
        let mut keys: Vec<&str> = ZH_HANS.iter().map(|&(k, _)| k).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), ZH_HANS.len(), "duplicate English key");
        for &(en, zh) in ZH_HANS {
            assert!(!zh.is_empty() && zh != en, "{en:?}: empty or untranslated");
            assert!(!zh.contains(['\\', '"', '\0']), "{en:?}: value needs C escaping");
            assert!(zh.chars().any(|c| c as u32 >= 0x3000) || en.contains('$'), "{en:?}: no CJK in {zh:?}");
        }
    }

    #[test]
    fn auto_paper_prefix() {
        assert_eq!(zh_hans("Auto: Kodak 2393").as_deref(), Some("自动: Kodak 2393"));
        assert_eq!(zh_hans("Auto: Lith Print").as_deref(), Some("自动: Lith 印相"));
        assert_eq!(zh_hans("Kodak 2393"), None);
        assert_eq!(zh_hans("Portra 400"), None);
    }
}
