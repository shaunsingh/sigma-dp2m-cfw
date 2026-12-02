// fr80 BE address map (m5slave Firm.bin)

.equ MAX_PACKED_MODE,     219
.equ PACKED_NEG_FLAT0,    199
.equ PACKED_BW_FLAT0,     215
.equ LUT3D_STRIDE,        0x1028

.equ SYM_MDF_OPEN,        0x0048AB80
.equ SYM_MDF_CLOSE,       0x0048ABAA
.equ SYM_MDF_READ,        0x0048ABD0

.equ SYM_CC_MATRIX_Q7,    0x8000CC44
.equ SYM_COLORSPACE_RAM,  0x80001B88
.equ SYM_MCAS_MAT_SHADOW, 0x80012E46
.equ SYM_COMMIT_CCMAT,    0x004B1F20
.equ SYM_STOCK_MATRIX,    0x0053BEF0
.equ SYM_STOCK_LUTSEL,    0x004950E0
.equ SYM_STOCK_MCAS_PRE,  0x004B3546
.equ SYM_MEMCPY,          0x004A201C
.equ SYM_COMMIT_MCAS,     0x004B2088
.equ SYM_GET_JOB_CM,      0x004DD702
.equ SYM_GET_JOB_1D,      0x004DD72A
.equ SYM_CS_SET_ORIG,     0x00497674
.equ SYM_CS_EXF_ORIG,     0x004D4FF4
.equ SYM_IPC_SLOT_COMMIT, 0x004DCC48
.equ SYM_EXIF_WRITE_CS,   0x00512E30
.equ SYM_HW_JPEG_ENCODE,  0x004D3E82
.equ SYM_HW_JPEG_RUN,     0x004D8496
.equ SYM_PREV_BARS,       0x004D38AA
.equ SYM_MEMSET_RECT,     0x005388E0
.equ SYM_GET_IMG_DIM,     0x004D4E56
.equ SYM_STRIDE_DEFAULT,  0x004907CA
.equ SYM_STRIDE_3,        0x00490968
.equ SYM_STRIDE_4,        0x00490B06
.equ SYM_STRIDE_5,        0x00490CA4

// scratch 0x80100000..0x8010F308 (> .bss 0x800F4C60, < HW JPEG 0x8050E000; avoids async EXIF THUMB 0x81046580..0x8105A580)
.equ SCRATCH_HALO_GRID,   0x80100000
.equ SCRATCH_HALO_CORE,   0x80101100
.equ SCRATCH_FILL_GRID,   0x80102200
.equ SCRATCH_BLUR_LINE,   0x80103300  // 256 B: scaled halo LUT in driver, then 1D halo/fill rows in engine
.equ SCRATCH_GRAIN_SCALE, 0x80103400
.equ SCRATCH_SD_LUT,      0x80103500
.equ SCRATCH_SD_NREAD,    0x80104540
.equ SCRATCH_CROP_MODE,   0x80104544  // active crop enum (0..5) passed from spatial_driver -> crop_enc
.equ SCRATCH_SD_PATH,     0x80104550
.equ SCRATCH_SAK_MAGIC,   0x801047F8  // +0 magic 'SAK2', +4 cached lut3d VA
.equ SCRATCH_SAK_CACHE,   0x80104800  // 4096 x 8 B = 32 KB (ends 0x8010C800)
.equ SCRATCH_SAK_VERTS,   0x8010C800  // 17 x 9 x 9 vertices, two words each: Y:Cb in 16-bit lanes, then Cr

// rom map (must stay < 0x00800000, 8 MB NOR limit)
.equ VA_YCC_SUB,          0x005D03C0
.equ VA_HALO_OPT_LUT,     0x005D2000
.equ VA_GRAIN_ENVS,       0x005D2100
.equ VA_MODE_META,        0x005D2400
.equ VA_MONO_TABLE,       0x005D2800
.equ VA_MCAS_IDENT,       0x005D2900
.equ VA_SD_PATH_TMPL,     0x005D2B00
.equ VA_FX_LEVELS,        0x005D2B10  // 8 B: [0, g_low, g_med, g_high, 0, h_low, h_med, h_high]
.equ VA_CLAMP_CENTER,     0x005D2D00  // 0x5D2C00 + 256: saturating LUT for [-256..+767] -> [0..255]
.equ VA_CMCM_TABLE,       0x005D3000
.equ VA_CROP_SIZES,       0x005D4900  // 4 x (u16 w, u16 h) supported 3:2 capture resolutions
.equ VA_CROP_TABLE,       0x005D4910  // 4 sizes x 5 modes x (u16 x, u16 y, u16 w, u16 h)
.equ VA_CROP_GRID,        0x005D49B0  // 6 x (u8 gw, u8 gh) isotropic pyramid dims for crop_mode 0..5
.equ VA_CROP_LOOKUP,      0x005D49C0
.equ VA_CROP_ENC_HOOK,    0x005D4A40
.equ VA_CROP_PREV_HOOK,   0x005D4B40
.equ VA_MCAS_SRGB,        0x005D5000
.equ VA_MCAS_ARGB,        0x005E7000
.equ VA_LUTS_SRGB,        0x005F9000
.equ VA_LUTS_ARGB,        0x006B7000
.equ VA_BW_TONER_40,      0x00775000
.equ VA_LUT3D_SRGB,       0x0077A000
.equ VA_LUT3D_ARGB,       0x00380000
.equ VA_NEG_META_SUB,     0x00405900
.equ VA_NEG_INV_SUB,      0x00405A00
.equ VA_NEG_AFFINE,       0x00405FE0
.equ VA_NEG_CMCM_TABLE,   0x00406000
.equ VA_NEG_LUTS_SRGB,    0x00407000
.equ VA_NEG_LUTS_ARGB,    0x0041C000
