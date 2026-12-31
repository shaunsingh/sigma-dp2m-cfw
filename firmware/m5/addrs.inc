// fr80 BE address map (m5slave Firm.bin)

.equ MAX_PACKED_MODE,     233
.equ PACKED_NEG_FLAT0,    199
.equ PACKED_BW_FLAT0,     215
.equ PACKED_FP0,          220
.equ PACKED_DUOTONE0,     225
.equ PACKED_DUOTONE_END,  232
.equ PACKED_BTOP,         233
.equ LUT3D_STRIDE,        0x1028

.equ SYM_LINK_REPLY,      0x004E20EE  // M6M link: per-cmd reply builder (unknown cmd -> 0xF8)
.equ SYM_LINK_ACK,        0x004E1BA8  // M6M link: 0xF0 ack, returns reply length
.equ SYM_LINK_EXEC,       0x004E2242  // M6M link: per-cmd handler, after the reply

.equ SYM_CC_MATRIX_Q7,    0x8000CC44
.equ SYM_COLORSPACE_RAM,  0x80001B88
.equ SYM_MCAS_MAT_SHADOW, 0x80012E46
.equ SYM_COMMIT_CCMAT,    0x004B1F20
.equ SYM_STOCK_MATRIX,    0x0053BEF0
.equ SYM_STOCK_MATRIX_CM, 0x0053C178
.equ SYM_STOCK_LUTSEL,    0x004950E0
.equ SYM_STOCK_MCAS_PRE,  0x004B3546
.equ SYM_MEMCPY,          0x004A201C
.equ SYM_COMMIT_MCAS,     0x004B2088
.equ SYM_GET_JOB_LDC,     0x004DD55C
.equ SYM_GET_JOB_CM,      0x004DD702
.equ SYM_GET_JOB_1D,      0x004DD72A
.equ SYM_CS_SET_ORIG,     0x00497674
.equ SYM_CS_EXF_ORIG,     0x004D4FF4
.equ SYM_IPC_SLOT_COMMIT, 0x004DCC48
.equ SYM_EXIF_WRITE_CS,   0x00512E30
.equ SYM_HW_JPEG_RUN,     0x004D8496
.equ SYM_PREV_BARS,       0x004D38AA
.equ SYM_MEMSET_RECT,     0x005388E0
.equ SYM_GET_IMG_DIM,     0x004D4E56
.equ SYM_STRIDE_DEFAULT,  0x004907CA
.equ SYM_STRIDE_3,        0x00490968
.equ SYM_STRIDE_4,        0x00490B06
.equ SYM_STRIDE_5,        0x00490CA4
.equ SYM_SGAIN_BUILD,     0x0053DDE4
.equ SYM_SGAIN_CACHE_AP,  0x80001614
.equ SYM_SGAIN_TBLS,      0x8000D4D0
.equ SYM_F32_TO_U32,      0x005307D6
.equ SYM_HN_STAGE,        0x005419BC
.equ SYM_HN_TABLE,        0x005728B0
.equ SYM_B2Y_YNR,         0x004B28C4
.equ SYM_SPR_MEMCPY,      0x00531CFC
.equ SYM_SHARP_TAIL,      0x00497F24
.equ SYM_SHARP_IDX,       0x800014A0
.equ SYM_SHARP_RESTORE,   0x00497CD4
.equ SYM_SHARP_GAIN_SET,  0x004B42DE
.equ SYM_CONTRAST_UPD,    0x004979A0
.equ SYM_SET_GMACTL,      0x004B2BC6

// verified 1-cycle CPU-local SRAM: dead T01 boot stack 0x00008F3C..0x000096EB (1,968 B; identical DP1M/DP2M/DP3M)
.equ SCRATCH_CLAMP_LUT,   0x00008F40  // 1024 B 1-cycle SRAM copy of VA_CLAMP_LUT (384 zero + 256 id + 384 0xFF)
.equ SCRATCH_CLAMP_CENTER,0x000090C0  // SCRATCH_CLAMP_LUT + 384: saturating LUT for [-384..+639] -> [0..255]
.equ SCRATCH_GRAIN_SCALE, 0x00009340  // 256 B pre-scaled grain envelope (ends 0x9440)
.equ SCRATCH_BLUR_LINE,   0x00009440  // 256 B: scaled halo LUT in driver, then 1D halo/fill rows in engine (ends 0x9540)
.equ SCRATCH_HDF_CB_1D,   0x00009540  // 84 B 1D vertically blended HDF Cb row for ycc (ends 0x9594)
.equ SCRATCH_HDF_CR_1D,   0x00009594  // 84 B 1D vertically blended HDF Cr row for ycc (ends 0x95E8)
.equ SCRATCH_SF_CBCR_1D,  0x000094E4  // 324 B Q1 packed (cb<<16)|cr HDF row for scatter_fast (81x4, ends 0x9628)
.equ SCRATCH_FAST_FRAME,  0x000096C0  // 1-cycle SRAM local frame (ycc -4..-200 = 0x95F8..0x96BF; fg_halo -4..-168; scatter_fast -4..-136; 44 B < T01_SP)

// Milbeaut on-chip Work SRAM: persistent NOR-flasher SRAM 0x6A010000..0x6A0104D7 (1,240 B, idle during shooting)
.equ SCRATCH_TONER_BUF,   0x6A010000  // 512 B staged B&W / DuoTone toner LUT (ends 0x6A010200)
.equ SCRATCH_NEG_Y00,     0x6A010000  // 1024 B (256 x i32) C-41 Y00 table (ephemeral in neg_inv, ends 0x6A010400)
.equ SCRATCH_NEG_YM,      0x6A019D00  // 1024 B (256 x u32) C-41 packed Cb:Cr ym table (ends 0x6A01A100)
.equ SCRATCH_NEG_CB,      0x6A01A100  // 2048 B (256 x 2 x u32) C-41 Cb table (ends 0x6A01A900)
.equ SCRATCH_NEG_CR,      0x6A01A900  // 2048 B (256 x 2 x u32) C-41 Cr table (ends 0x6A01B100)
.equ SCRATCH_SF_ROW_CACHE, 0x6A010200 // 480 B (6 x 80 B) active grid-row cache for scatter_fast / ycc (ends 0x6A0103E0)
.equ SCRATCH_C41_WORK,    0x6A010400  // 136 B (17 x 8 B) precomputed C-41 table for ycc (ends 0x6A010488)
// ephemeral stage[4]-only Work SRAM (after MDF_W_close, T06 SP >= 0x6A01C974; 372 B margin)
.equ SCRATCH_SAK_VERTS_SRAM, 0x6A019D00 // 5,508 B (17x9x9x4) hot Sakamoto Y:Cb words (ends 0x6A01B284)
.equ SCRATCH_SAK_CR_SRAM,    0x6A01B284 // 1,377 B (17x9x9x1) hot Sakamoto Cr bytes (ends 0x6A01B7E5)
.equ SCRATCH_SAK_CACHE_SRAM, 0x6A01B800 // 4,096 B (512 x 8 B) Work-SRAM Sakamoto cache (ends 0x6A01C800)

// SDRAM scratch 0x80100000..0x80113500 (> .bss 0x800F4C60, < HW JPEG 0x8050E000; avoids async EXIF THUMB 0x81046580..0x8105A580)
.equ SCRATCH_HALO_GRID,   0x80100000
.equ SCRATCH_HALO_CORE,   0x80101100
.equ SCRATCH_FILL_GRID,   0x80102200
.equ SCRATCH_SD_LUT,      0x80103500
.equ SCRATCH_CROP_MODE,   0x80104544  // active crop enum (0..6) passed from spatial -> crop_enc
.equ SCRATCH_STRENGTH,    0x80104548  // active color effect strength enum (0..10) passed from cs_set -> pipeline
.equ SCRATCH_QUARTZ_DATE, 0x8010454C  // packed 19-bit quartz date (fmt[2:0], yy_off[6:0], mm[3:0], dd[4:0]), 0=Off
.equ SCRATCH_VIG_MAGIC,   0x801047E4  // "VIG1" (0x56494731) guarding unzeroed SDRAM on cold boot
.equ SCRATCH_VIG_CACHED,  0x801047E8  // last vignette mode baked into hardware SpatialGain LUT
.equ SCRATCH_VIG_EFF,     0x801047EC  // headroom-capped Q10 radial lift coeff shared across ch0/ch1/ch2
.equ SCRATCH_SAK_STR,     0x801047F4  // cached strength for SCRATCH_SAK_VERTS
.equ SCRATCH_SAK_MAGIC,   0x801047F8  // +0 magic 'SAK2', +4 cached lut3d VA
.equ SCRATCH_LP_STATE,    0x8010A000  // link LUT push: +0 magic, +4 entry being written, +8 entry to copy at exec, +12 push tag
.equ SCRATCH_LP_JOBID,    0x8010A010  // 24 B: push id per M5 job_id (0 = none), set at cmd 0x20
.equ SCRATCH_LP_ENT0,     0x80114000  // 8 x {0x100 | id when complete, crc32, slot, 0} + 4160 B LUTn.BIN by id & 7 (ends 0x8011C280)
.equ LP_STRIDE,           0x1050
.equ LP_MAGIC,            0x4C503032  // "LP02" guarding unzeroed SDRAM on cold boot
.equ VA_LINK_REPLY,       0x0076B500
.equ VA_LINK_EXEC,        0x0076B680
.equ VA_LINK_BIND,        0x0076B780
.equ SCRATCH_SAK_VERTS,   0x8010C800  // 17 x 9 x 9 x 4 B Y:Cb words (5,508 B, ends 0x8010DD84)
.equ SCRATCH_SAK_CR,      0x8010DD84  // 17 x 9 x 9 x 1 B Cr bytes (1,377 B, ends 0x8010E2E5)
.equ SCRATCH_LUT1D_BUF,   0x80110000  // 4096 B blended 1D tone LUT
.equ SCRATCH_MAT_TMP,     0x80111200  // 32 B blended Q10 CMCM or Q7 mono commit block
.equ SCRATCH_HDF_CB,      0x80111300  // 4352 B 128-biased 80x53 HDF Cb grid
.equ SCRATCH_HDF_CR,      0x80112400  // 4352 B 128-biased 80x53 HDF Cr grid

// rom map (must stay < 0x00800000, 8 MB NOR limit)
.equ VA_YCC_SUB,          0x00753000
.equ VA_HALO_OPT_LUT,     0x005D2000
.equ VA_GRAIN_ENVS,       0x005D2100
.equ VA_MODE_META,        0x005D2400
.equ VA_MONO_TABLE,       0x005D2800
.equ VA_MCAS_IDENT,       0x005D2900
.equ VA_FX_LEVELS,        0x005D2B10  // 8 B: [0, g_low, g_med, g_high, 0, h_low, h_med, h_high]
.equ VA_CLAMP_LUT,        0x005D2C00
.equ VA_CLAMP_CENTER,     0x005D2D80  // 0x5D2C00 + 384: saturating LUT for [-384..+639] -> [0..255]
.equ VA_CMCM_TABLE,       0x005D3000
.equ VA_CROP_SIZES,       0x005D4900  // 4 x (u16 w, u16 h) supported 3:2 capture resolutions
.equ VA_CROP_TABLE,       0x005D4910  // 4 sizes x 6 modes x (u16 x, u16 y, u16 w, u16 h)
.equ VA_CROP_GRID,        0x005D49D0  // 7 x (u8 gw, u8 gh) isotropic pyramid dims for crop_mode 0..6
.equ VA_CROP_LOOKUP,      0x005D49E0
.equ VA_MCAS_SRGB,        0x005D5000
.equ VA_MCAS_ARGB,        0x005E7000
.equ VA_LUTS_SRGB,        0x005F9000  // 190 x 512 B lossless run-length 1D LUT sRGB (256 x u16 counts)
.equ VA_LUTS_ARGB,        0x00611000  // 190 x 512 B packed 1D LUT AdobeRGB
.equ VA_BW_TONER_40,      0x00629000  // 40 x 512 B B&W toner
.equ VA_LUT3D_SRGB,       0x0062E000  // 132 x 0x1028 B Q1 3D LUT sRGB
.equ VA_LUT3D_ARGB,       0x006B4000  // 132 x 0x1028 B Q1 3D LUT AdobeRGB
.equ VA_NEG_META_SUB,     0x0073A000
.equ VA_NEG_INV_SUB,      0x0073A100
.equ VA_NEG_AFFINE,       0x0073A6D8  // 10 words: (Y, Cb:Cr) origin & Y/Cb/Cr slopes, Cb/Cr clamp offsets
.equ VA_NEG_CMCM_TABLE,   0x0073A700  // 21 x 32 B Q10 CMCM (199..=219)
.equ VA_NEG_LUTS_SRGB,    0x0073AA00  // 21 x 512 B packed 1D LUT sRGB
.equ VA_NEG_LUTS_ARGB,    0x0073D400  // 21 x 512 B packed 1D LUT AdobeRGB
.equ VA_STR_ALPHA_Q8,     0x0073FE00  // 11 x u16 Q8 alpha table (22 B)
.equ VA_STOCK_CMCM_Q10,   0x0073FE20  // 5 x 32 B stock Q10 CMCM (cm=4..8)
.equ VA_ARGB_STD_LUT,     0x00740000  // 4096 B AdobeRGB standard baseline 1D LUT
.equ VA_STR_CS_SET,       0x00741000
.equ VA_STR_BLEND_CMCM,   0x00741040
.equ VA_STR_BLEND_MONO,   0x00741240
.equ VA_STR_BLEND_LUT1D,  0x00741340
.equ VA_STR_BLEND_MCAS,   0x00741540
.equ VA_STR_SAK_EXPAND,   0x007416C0
.equ VA_STR_BLEND_TONER,  0x00741880
.equ VA_STR_SEPIA_SCALE,  0x00741980
.equ VA_STR_FP_SPATIAL,   0x00741B00
.equ VA_FP_CMCM_TABLE,    0x00755000  // 13 x 32 B Q10 CMCM (220..=232)
.equ VA_FP_MCAS_SRGB,     0x00755200  // 4 x 0x200 B MCAS sRGB (220..=223)
.equ VA_FP_MCAS_ARGB,     0x00755A00  // 4 x 0x200 B MCAS AdobeRGB (220..=223)
.equ VA_FP_LUT3D_SRGB,    0x00756200  // 4 x 0x1028 B Q1 3D LUT sRGB (220..=223)
.equ VA_FP_LUT3D_ARGB,    0x0075A2A0  // 4 x 0x1028 B Q1 3D LUT AdobeRGB (220..=223)
.equ VA_FP_LUTS_SRGB,     0x0075E400  // 13 x 512 B packed 1D LUT sRGB (220..=232)
.equ VA_FP_LUTS_ARGB,     0x0075FE00  // 13 x 512 B packed 1D LUT AdobeRGB (220..=232)
.equ VA_FP_TONER,         0x00761800  // 8 x 512 B DuoTone (dCb, dCr) toner (225..=232)
.equ VA_CMCM_INVG_Q10,    0x00762800  // 256 x u16 Q10 inverse mean CMCM row gain for gain-aligned 1D LUT strength blend
.equ VA_SGAIN_BUILD_HOOK, 0x00762A00  // SpatialGain_Build (0x4E94BA) hook: job vig_mode + headroom cap + cache invalidation
.equ VA_SGAIN_MOD_HOOK,   0x00762BE0  // SpatialGain_Fill  (0x546D06) hook: circular 14-bit RAW vignette lift
.equ VA_VIG_COEFFS,       0x00762CE0  // 4 x i16 Q10 radial lift coefficients [0, +102, +205, +307]
.equ VA_HDF_OPT_LUT,      0x0074AC00  // 256 B GR HDF highlight energy curve
.equ VA_HDF_LEVELS,       0x0074AD00  // 4 B: [0, 72, 148, 255]
.equ VA_IPC_UNPK_EXT,     0x0074AD20  // ipc_unpack extension: HDF [20:19] + validated quartz date
.equ VA_SCATTER_BLUR121,  0x0074AE00  // 2-pass zero-mul [1,2,1]/4 binomial gaussian (bias 0 or 128)
.equ VA_SCATTER_BLUR5SYM, 0x0074B000  // 5-tap separable box blur with exact neutral-128 rounding
.equ VA_SCATTER_HDF_PYR,  0x0074B280  // 80x53 peak_rgb HDF pyramid + halation pre-fusion + 3-plane blur
.equ VA_SCATTER_BLUR_DUAL,0x0074BE00  // dual-scale 2x[1,2,1]/4 + 3x5-tap 50/50 SWAR plane blur
.equ VA_QUARTZ_IMPRINT,   0x0074C000  // crop-aware 4:2:2 quartz date back optical imprinter
.equ VA_QUARTZ_LUT,       0x0074C800  // 256 x 4 B [Y, Cb, Cr, alpha] optical phosphor ramp
.equ VA_QUARTZ_GLYPHS,    0x0074CC00  // 11 x 32x48 pre-bloomed slanted 7-segment glyphs (16,896 B)
.equ VA_GRAIN_FAST,       0x00750E00  // merged SWAR pure-grain, scatter, & fused scatter+grain fast paths
.equ VA_AFN_HOOK,         0x00762D00  // Im_AFN radial mesh, cache, guards, and two-pass plane rotation
.equ VA_AFN_SIZES,        0x00764000  // 4 x 48 B fixed-point geometry and tiling constants
.equ VA_AFN_PROFILE,      0x00764100  // "AFN2" + signed Q30 k1/k2/k3/zoom (20 B)

.equ AFN_MMIO,            0x40160000
.equ AFN_CLKSTOP,         0x5000000A
.equ SCRATCH_AFN_CACHE,   0x80120000  // 64 B header; magic, geometry key, build/rebase counters
.equ SCRATCH_AFN_DESC,    0x80120040  // 64-aligned, at most 5550 x 64 B (ends 0x80176BC0)

// hardware IQ pipeline scratch & Bank A ROM map
.equ SCRATCH_IQ_ACTIVE,   0x80104800  // u32 (0x49510000 | iq_bits[15:0]) active job IQ config: [7:0] cmd[0x31], [8] DR+ fit, [15:9] DR+ params (cmd[0x34])
.equ SCRATCH_JOB_IQ,      0x80104840  // 16 x u32 per-slot IQ words (ends 0x80104880)
.equ SCRATCH_RGB_LUT_R,   0x80105000  // 4096 B R-channel 1D LUT (ends 0x80106000)
.equ SCRATCH_RGB_LUT_G,   0x80106000  // 4096 B G-channel 1D LUT (ends 0x80107000)
.equ SCRATCH_RGB_LUT_B,   0x80107000  // 4096 B B-channel 1D LUT (ends 0x80108000)
.equ SCRATCH_TONER_RGB,   0x80108000  // 768 B (3 x 256 B R/G/B toner map, ends 0x80108300)
.equ SCRATCH_DR_LUT1D,    0x80109000  // 4096 B remapped gamma lut (ends 0x8010A000)

.equ VA_IQ_IPC_EXT,       0x00764200
.equ VA_IQ_HN_STAGE,      0x00764280
.equ VA_IQ_HN_GET0,       0x007642C0
.equ VA_IQ_HN_GET1,       0x00764320
.equ VA_IQ_YNR_HOOK,      0x00050A00
.equ VA_IQ_SPR_HOOK,      0x00764500
.equ VA_IQ_SHARP_HOOK,    0x00050B00
.equ VA_IQ_CONTRAST_HOOK, 0x00764800
.equ VA_IQ_LUT1D_COMMIT,  0x00764860
.equ VA_IQ_TONER_LUT1D,   0x00764980  // 0.00 s HW per-channel RGB 1D LUT engine for B&W Toners (151..190) & DuoTone (225..232)
.equ VA_AFN_ROT_LUT,      0x00764C00  // 32 x (i32 c_q30, i32 s_q30) = 256 B (ends 0x00764D00)
.equ VA_IQ_DR_IDX,        0x00764D00  // 2 x 4096 x u16 be linear shoulder indices (ends 0x00768D00)
.equ VA_IQ_DR_IDX_END,    0x00768D00
.equ VA_BTOP_Q7,          0x00768D00  // 20 B direct Q7 pure Foveon top-layer mono [0,0,128] bypassing CCMatrix
.equ VA_MATRIX_BODY,      0x00768E00  // hook_matrix body (ends <= 0x00769100)
.equ VA_IQ_DR_FIT,        0x00769100  // DR+ white-point fitted shoulder generator (ends <= 0x00769400)
.equ VA_IQ_DR_TBL,        0x00769400  // u16 be, byte offsets: +0x00 knee q10 x12 ([1..7] = 30..90% of W, [8..10] = auto per level,
                                      // [0]/[11] unused), +0x18 limit log2 q12 x4, +0x20 limit 2^-x q10 x4,
                                      // +0x28 shape c x4 ([3] unused: follow curve)
.equ VA_IQ_LOG2,          0x00769440  // 4096 x u16 be round(log2(i) * 4096), [0] = 0 (ends 0x0076B440)

// NOR service (service.fr80) & the hooks the M5 runs into while it starts: own sector, not Bank A
.equ VA_SVC_REPLY,        0x00050000
.equ VA_SVC_EXEC,         0x00050200
.equ VA_SVC_NOR,          0x00050600  // runs from SVC_SRAM
.equ SVC_NOR_LEN,         0x400
.equ SVC_SRAM,            0x6A010000  // like the stock flasher
.equ SVC_MAGIC,           0x53564331  // "SVC1"
.equ SVC_VERSION,         0x01000000
.equ SCRATCH_SVC_STATE,   0x8010A030  // 12 B: +0 magic, +4 {version, result, seq, sector}, +8 crc32
.equ SCRATCH_SVC_BUF,     0x80180000  // 64 KB sector on its way to the NOR (ends 0x80190000)
.equ SVC_CMD,             0x6E        // link command
.equ SVC_OK,              1
.equ SVC_REFUSED,         2
.equ SVC_BAD_CRC,         3
.equ SVC_ERASE,           4
.equ SVC_PROGRAM,         5
.equ SVC_VERIFY,          6
.equ SEC_FIRST,           0x04
.equ SEC_BANK_A,          0x5D
.equ SEC_LAST,            0x7F
.equ PDR_LINK,            0x5A7       // bit 4 ready: goes up, the M6M sends 1 block. bit 5 busy: it waits & keeps the power on

// rescue program (rescue.fr80): own sector, own SRAM, runs on after the rest of the M5 is gone
.equ VA_RESCUE,           0x00080000
.equ RSC_LEN,             0x800       // sum of the words = 0
.equ RSC_VERSION,         0x81000000
.equ RSC_SRAM,            0x6A011000
.equ RSC_FRAME,           0x6A011800  // 320 B
.equ RSC_TX,              0x6A011940  // 64 B
.equ RSC_STATE,           0x6A011980  // {version, result, seq, sector}, crc32, own log entry
.equ RSC_STACK,           0x6A011C00

// start-up check (boot.fr80), behind the rescue program
.equ STOCK_START,         0x00482B88  // what the reset vector points to
.equ VA_BOOT,             0x00082B88  // same w/ bit 22 off
.equ BOOT_INIT,           0x00082C00  // stock 0x482B88..0x482FEA: buses, clocks, SDRAM, ports. boot_tail follows
.equ RESET,               0x000FFFFC  // reset vector, all of these are 1 bit apart:
                                      //   0x0078....  1st install (rescue/install.c), SEC_KEY0 jumps to boot.fr80. blank in
                                      //               stock & the only place its NOR driver gets to: that one runs from the
                                      //               chip's 3rd bank (0x400000..0x6FFFFF)
                                      //   0x0068....  same w/ SEC_KEY, before the core gets written
                                      //   0x0048....  stock
                                      //   0x0008....  boot.fr80
.equ SEC_KEY0,            0x78
.equ SEC_KEY,             0x68
.equ VA_LOG,              0x00090000  // sector of its own
.equ LOG_LEN,             0x400
.equ LOG_HALF,            0x200
