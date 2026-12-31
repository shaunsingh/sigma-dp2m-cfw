#ifndef DP2M_H
#define DP2M_H

#ifdef __ASSEMBLER__
#define ARGB_FB_ADDR   0xA21D8C00
#else

#include <stddef.h>
#include <stdint.h>
#include "model.h"

/* rt.S */
void *memcpy(void *d, const void *s, size_t n);
void *memmove_forward(void *d, const void *s, size_t n); // overlap requires d <= s
void *memset(void *d, int c, size_t n);

/* stock icon lookup result: 8bpp tile, rows of w */
struct icon { const uint8_t *data; uint16_t w, h; };

/* stock M6M ABI (S3, Thumb unless noted); symbols are absolute, defined in stock.S */
uint32_t stock_get_cm(void);
uint32_t stock_get_grid(void);
uint32_t stock_get_expo_mode(void);
uint32_t stock_ui_screen_id(void);
uint32_t stock_lv_active(void);
void stock_lv_refresh(void);
void stock_lv_mono(uint32_t lv_mode, uint32_t cm);
void stock_lv_cmcm(uint32_t lv_mode, uint32_t cm);
void stock_get_lv_cc7(void *buf);
void stock_get_lv_ccn(void *buf);
void stock_grid_draw(uint32_t arg);
void stock_zoom_draw(void);
void stock_lcd_pwm_set(uint32_t duty);
void stock_af_box_save(const uint16_t *rect);
void stock_fill_rect(const uint16_t *rect, const uint16_t *rgba);
void stock_flush_rect(int32_t x0, int32_t y0, int32_t x1, int32_t y1);
uint32_t stock_accel_x(void);
uint32_t stock_accel_y(void);
void stock_b2y_set_mat(void *mat);                                   /* ARM */
int32_t stock_b2y_set_mcas(uint32_t enable, const void *param);      /* ARM */
int32_t stock_b2y_set_mono(const void *param);                       /* ARM */
void stock_b2y_set_gamma(uint32_t ch, const void *lut, uint32_t sz); /* ARM */
const struct icon *stock_icon(uint32_t id);                          /* 0 = unknown id */
void stock_nor_write(uint32_t off, uint32_t n, const void *buf);     /* NOR bank 0 read-modify-write */
void stock_cur_backup(void);                                         /* shooting settings -> pre-custom backup */
void stock_cur_restore(void);                                        /* pre-custom backup -> shooting settings */
void stock_cur_apply(void);                                          /* re-apply the shooting settings */
uint32_t stock_slot_same(uint32_t slot);                             /* 1 = custom slot matches the shooting settings */
void stock_still_apply(void);
void stock_movie_apply(void);
void stock_lv_status_cm(uint32_t cm);
void stock_pb_info_cm(uint32_t cm);
uint32_t stock_text(uint32_t lang, const char *s, int32_t n, uint32_t px, uint32_t weight, uint32_t outline,
                    uint32_t narrow, const uint16_t *rect, uint32_t style, uint32_t z);
void stock_font_scale(uint32_t num, uint32_t den);
void stock_disp_init(void);
void stock_screen_post(uint32_t type, uint32_t arg);
void stock_screen_goto(uint32_t screen_id);
void stock_osd_clear(void);
void stock_osd_commit(void);
void stock_argb_clear(void);
void stock_argb_commit(void);
uint32_t stock_busy_check(void);
void *stock_calloc(size_t n, size_t sz);
void stock_free(void *p);
void *stock_malloc(size_t sz);
void *stock_realloc(void *p, size_t sz);
void stock_psave_inhibit(uint32_t mask);
void stock_psave_release(uint32_t mask);
int32_t stock_rel_mpf(int32_t mpfid, void *blf);                    /* ARM */
int32_t stock_prcv_mbx(int32_t mbxid, void **ppk_msg);              /* ARM */
int32_t stock_snd_mbx(int32_t mbxid, void *pk_msg);                 /* ARM */
int32_t stock_get_tid(uint16_t *p_tskid);                           /* ARM */
int32_t stock_dly_tsk(uint32_t ms);                                 /* ARM */
int32_t stock_get_tim(uint64_t *p_systim);                          /* ARM; p_systim MUST be 8B-aligned */
int32_t stock_mdf_open(const char *path, uint32_t flags, uint32_t mode);
int32_t stock_mdf_close(int32_t fd);
int32_t stock_mdf_read(int32_t fd, void *buf, uint32_t len, uint32_t *got);
int32_t stock_mdf_fstat(int32_t fd, void *stat_buf);
int32_t stock_mdf_lseek(int32_t fd, int32_t off, uint32_t whence, uint32_t *pos);
int32_t stock_jpg_save1(uint8_t *job);
int32_t stock_jpg_save2(uint8_t *job);
int32_t stock_x3f_save(uint8_t *job);
uint16_t stock_app1_len(uint32_t hdr, uint32_t thumb, uint32_t prev);
int32_t stock_pad_align(int32_t fd, uint32_t pos, uint32_t align);
int32_t stock_file_write(int32_t fd, const void *buf, uint32_t len, uint32_t *written);
uint32_t stock_get_exp_comp(void);
void stock_set_exp_comp(uint32_t idx);
uint32_t stock_get_expo_sub(void);
uint32_t stock_mf_spot_active(void);
void stock_lv_ev_notify(void);
void stock_ae_solve_ui(void);
int32_t stock_timer_start(uint32_t id, uint32_t flag, uint32_t mode, uint32_t *out, uint32_t timeout); /* ARM */
uint32_t stock_ev_steps_f32(int32_t steps);
struct ycc_desc { uint16_t w, h, stride, align_w; uint32_t y, cb, cr; };
void stock_qv_black(const uint32_t *planes, uint32_t w, uint32_t h);
uint32_t stock_pb_resize(const struct ycc_desc *src, uint32_t src_fmt, struct ycc_desc *dst, uint32_t dst_fmt);
void stock_pb_clear_buf(uint32_t y_base);
void stock_rtc_get(void *rtc8); /* ARM: { u16 y; u8 m, d, H, M, S, wday; } */
int32_t stock_mdf_create(const char *path, uint32_t flags);
int32_t stock_mdf_write(int32_t fd, const void *buf, uint32_t len, uint32_t *got);
int32_t stock_mdf_opendir(const char *path, uint32_t *handle_out);
int32_t stock_mdf_readdir(uint32_t handle, void *dirent_out);
int32_t stock_mdf_closedir(uint32_t handle);
int32_t stock_mdf_remove(const char *path);
uint32_t stock_fw_validate(const char *path);
const void *stock_osd_fb(void);
void stock_osd_blit(const uint8_t *data, int32_t x, int32_t y, uint32_t w, uint32_t h,
                    uint32_t hi, uint32_t lo, uint32_t trans, uint32_t flag);
void stock_osd_rect(const uint16_t *rect, uint32_t fg, uint32_t bg, uint32_t border);
void stock_osd_focus_box(const uint16_t *rect, uint32_t style);
void stock_qs_draw_bar_bg(uint32_t a, uint32_t b);
void stock_qs_draw_bottom(void);
void stock_qs_key_handler(uint32_t key);
void stock_qs_draw(void);
void stock_qs_close_sub(uint32_t arg);
void stock_cqs_draw(void);
void stock_cqs_key(uint32_t key);
void stock_pic_draw(void);
void stock_pic_key(uint32_t key);
void stock_pic_open(void);
void stock_menu_refresh_flags(void);
const struct menu_row *stock_get_menu_table(uint32_t id);
int32_t stock_menu_cur_idx(const struct menu_row *rows);
uint32_t stock_get_focus_mode(void);
uint32_t stock_get_lang(void);
const char *stock_ui_string(uint32_t sid, uint32_t lang);
void stock_osd_clear_bg(uint32_t arg);
void stock_draw_title_bar(const char *title, uint32_t a, uint32_t b);
const char *stock_menu_val_str(const struct menu_row *tbl, uint32_t idx);
uint32_t stock_menu_row_icon(const struct menu_row *tbl, uint32_t idx);
uint32_t stock_menu_pk_icon(const struct menu_row *tbl, uint32_t idx);
void stock_draw_menu_row(uint32_t idx, uint32_t sel, uint32_t en, uint32_t style,
                         const char *lbl, const char *val, uint32_t icon, uint32_t a7, uint32_t open);
void stock_draw_picker(const struct menu_row *tbl, uint32_t idx, uint32_t sel, uint32_t a3);
uint32_t stock_menu_count(const struct menu_row *tbl);
void stock_open_play(void);
void stock_lv_goto(void);
void stock_movie_exit(void);
uint32_t stock_s1_half_pressed(void);
void stock_mf_spot_post(uint32_t ev, uint32_t a1, uint32_t a2, uint32_t a3);
void stock_mf_spot_st2_ev3(void);
uint32_t stock_mf_tick_mode(void);
uint32_t stock_mf_ring_open(void);
void stock_mf_ring_clear(void);
int32_t stock_mf_ring_get(void);
uint32_t stock_mf_afmf_guard(void);
void stock_afif_move_mf(int32_t delta);
uint32_t stock_afif_move_relative(uint32_t dir, uint32_t pulses, uint32_t wait);
int32_t stock_focus_get_pos(void);
int32_t focus_dist_mm(void);
int32_t focus_mm_to_pulse(int32_t mm);
void stock_af_start(void (*cb)(void));
uint32_t stock_afproc(void);
void stock_rls_key_notify(void);
uint32_t stock_get_lv_av(void);
uint32_t stock_mf_unit_get(void);
uint32_t stock_wid07_key(void);
void stock_wid07_mf_bar_draw(void);
void stock_wid07_clear(void);
uint32_t stock_rls_ready(uint32_t flags);
uint32_t stock_af_get_result(void);
void stock_temp_mode_wake_3s(void);
uint32_t stock_lv_disp_get(void);
uint32_t stock_get_usb_mode(void);
int32_t stock_usb_ep0_class_req(const uint8_t *setup, uint8_t *buf, uint16_t *reply_len);
void stock_ptp_reset(void);
void stock_ptp_send_data(uint32_t len);
void stock_ptp_send_resp(uint32_t code);
void stock_ptp_send_resp_ex(uint32_t nparams, uint32_t code, uint32_t p1, uint32_t p2, uint32_t p3, uint32_t p4, uint32_t p5);
uint32_t stock_ptp_get_object_info(void);
uint32_t stock_ptp_chunk_clamp(uint32_t max_chunk, uint32_t *rem);
int32_t stock_dcf_select(uint32_t cb, uint32_t drive, uint32_t arg);
int32_t stock_dcf_get_path(uint32_t dcf_id, const char *ext, char *path_out);
void stock_ptp_disk_init(void *drv);                                 /* ARM */
void stock_ptp_disk_stat(void *drv, uint32_t *cl_sz, uint32_t *tot, uint32_t *free_cl); /* ARM */
uint32_t stock_is_usb_cable(void);
uint32_t stock_is_mwusb_vbus(void);
void stock_set_alert_flag(uint32_t mask);
uint32_t stock_is_usb_connected(void);
int32_t stock_im_jpeg_open(int32_t tmout_ms);       /* ARM */
void stock_im_jpeg_init(void);                      /* ARM */
int32_t stock_im_jpeg_set_qual(uint32_t quality);   /* ARM */
int32_t stock_im_jpeg_set_enc(const void *mng);     /* ARM */
int32_t stock_im_jpeg_start_enc(void *mng);         /* ARM */
int32_t stock_im_jpeg_close(void);                  /* ARM */
int32_t stock_ptp_recv_data(uint8_t **buf_out, uint16_t *err_resp_out);
uint32_t stock_ptp_get_object(void);
uint32_t stock_ptp_get_partial_object(void);
void stock_ptp_send_first(uint32_t total_len, uint32_t first_len);
void stock_usb_bulk_send(const void *buf, uint32_t len, uint32_t ep);
uint32_t stock_usb_ep_maxpkt(uint32_t ep);
void stock_usb_send_zlp(uint32_t ep);
int32_t stock_usb_rx_packet(void *buf);
void stock_usb_rx_done(void);
uint32_t stock_usb_snap_set(uint32_t code);
void stock_tv_set(uint32_t idx);
uint32_t stock_tv_get(void);
void stock_av_set(uint32_t idx);
uint32_t stock_av_get(void);
void stock_iso_set(uint32_t val);
uint32_t stock_iso_get(void);
void stock_wb_set(uint32_t idx);
uint32_t stock_wb_get(void);
void stock_awb_meas_store(const void *x, const void *y);
void stock_awb_preset_gains(void);
void stock_awb_preset(uint32_t idx);
uint32_t stock_nor_read(uint32_t id, uint32_t len, void *buf);
void stock_m5_hold(void);
void stock_m5_release(void);
uint32_t stock_cwb_write(void);
uint32_t stock_m5_xfer(const uint8_t *tx, uint32_t len, uint8_t *rx); /* hold, send, wait reply (6 tries); 0 ok */
uint32_t stock_m5_csum(const uint8_t *p, uint32_t n);                /* -(sum) & 0xFF */
uint32_t stock_m5_version(void *ver);                                 /* 2 x u32; 0 ok */
uint32_t stock_m5_busy(void);                                        /* line from the M5, 1 = busy */
uint32_t stock_m5_cmd20(uint32_t job);
uint8_t *stock_cap_job_base(uint32_t job);                            /* meta at +0xF60 */
extern uint8_t lp_job_id;                                             /* lut/lutpush.c: push id for cmd 0x20 */
void stock_scr_switch(uint32_t id, uint32_t arg);
int32_t stock_bat_mv(uint16_t *mv_out);
int32_t stock_imager_temp(int8_t *degc_out);
uint32_t stock_shutter_cnt(void);
int32_t stock_fpga_read_reg(uint32_t reg, uint8_t *val_out);
int32_t stock_fpga_write_reg(uint32_t reg, uint32_t val);
int32_t stock_imager_read_reg(uint32_t reg, uint8_t *val_out);
int32_t stock_imager_write_reg(uint32_t reg, uint32_t val);
uint32_t stock_get_shutter_mode(void);
uint32_t stock_flash_active(void);
uint32_t stock_shutter_close(uint32_t wait_flag);
void stock_cap_busy_set(uint32_t busy);
void stock_get_cable_flags(uint32_t *out);
uint32_t stock_clamp_tv_by_av(uint32_t av_id, int32_t *tv_q16);
uint32_t stock_clamp_av_by_tv(uint32_t tv_idx, int32_t *av_q16);
int32_t stock_ae_get_max_tv(uint32_t flag);
int32_t stock_ae_p_prog_tv(uint32_t mode, uint32_t sel, int32_t ev_q16);
uint32_t stock_ae_ui_bkt_mode(void);
uint32_t stock_nv_get_tv(void);
uint32_t stock_tv_wid_get(void);
void stock_nv_set_tv(uint32_t idx);
uint32_t stock_nv_get_av(void);
void stock_ae_sync_tv_from_nv(void);
void stock_tv_code_to_exif_rat(uint32_t tv_code, uint8_t *out);
uint32_t stock_tv_to_sec(uint32_t tv_code);
uint32_t stock_mech_shutter_exec(uint8_t *job);
uint32_t stock_rolling_shutter(uint8_t *job);
uint32_t stock_us_to_exp_rows(uint32_t *rows_out, uint32_t exp_us, uint32_t mode);
uint32_t stock_row_pclk(uint32_t mode);
void stock_fpga_iso_to_dgain(uint16_t *rgb, uint32_t iso);
uint32_t stock_intv_extra(void);
void stock_intv_next(void);
void stock_intv_start(void);
uint32_t stock_intv_cnt_get(void);
int32_t stock_sprintf4(char *buf, const char *fmt, uint32_t a, uint32_t b);
void stock_fpga_set_dgain(const uint16_t *rgb, uint32_t target);
int32_t stock_set_flg(uint32_t flgid, uint32_t setptn); /* ARM */
void stock_cap_trigger(void);
uint32_t stock_afif_move_abs(int32_t pos, uint32_t wait);
uint32_t stock_cap_pending_any(void);
uint32_t stock_m5_jobs_cnt(void);
void stock_hw_hist_sync(const uint8_t *y, uint32_t w, uint32_t h);
int32_t stock_ae_meter_ev(void);
uint32_t stock_ael_get(void);
void stock_lv_key(uint32_t key);
uint32_t stock_boot_early_init(void);
uint32_t stock_boot_mode_get(void);
void stock_read_boot_keys(uint32_t *out);
int32_t stock_adc_read(uint32_t ch, uint32_t *out);
void stock_pmic_power_off(void);
void stock_imager_pwr_wake(void);
uint32_t stock_imager_pwr_start(uint32_t f32_us);
void stock_imager_pwr_wait(void);
void stock_alarm_stop(uint32_t id);
void stock_shutter_close_isr(void);
void stock_tmr32_stop(uint32_t ch);                                  /* ARM */
int32_t stock_clr_flg(uint32_t id, uint32_t clrptn);                                           /* ARM */
int32_t stock_pol_flg(uint32_t id, uint32_t ptn, uint32_t mode, uint32_t *out);                /* ARM */
int32_t stock_twai_flg(uint32_t id, uint32_t ptn, uint32_t mode, uint32_t *out, uint32_t ms);  /* ARM */
int32_t stock_wai_sem(int32_t semid);                                           /* ARM */
int32_t stock_sig_sem(int32_t semid);                                           /* ARM */
struct rmbx {
    uint16_t wtskid;
    uint16_t pad;
    uint32_t pk_msg;
};
int32_t stock_ref_mbx(uint32_t mbxid, struct rmbx *out);                        /* ARM */

/* stock Milbeaut Im_REC hardware 2D filter + LUT DMA driver (ARM) */
struct im_rec_cmn {
    uint8_t  mode, src_fmt, dst_fmt, pad0;
    uint16_t opt, sx, sy, hstep, vstep, w, h, src_pit0, dx, dst_pit0, dy, pad1;
    uint32_t callback;
};
struct im_rec_edge_out {
    uint16_t kern[16];
    uint32_t src_addr, dst_addr;
    uint16_t p0, p1, p2, p3, bias, pad;
};
int32_t stock_rec_open(uint32_t ch, int32_t tmout);                             /* ARM */
int32_t stock_rec_init(uint32_t ch);                                            /* ARM */
int32_t stock_rec_ctrl_common(uint32_t ch, const struct im_rec_cmn *cmn);       /* ARM */
int32_t stock_rec_ctrl_edge_out(uint32_t ch, const struct im_rec_edge_out *eo); /* ARM */
int32_t stock_rec_set_lut_tbl(uint32_t ch, const uint8_t *const tbl[4]);        /* ARM */
int32_t stock_rec_start_sync(uint32_t ch);                                      /* ARM */
int32_t stock_rec_close(uint32_t ch);                                           /* ARM */

/* stock dark-frame cache (4 x 16B descriptors at M_DARK_CACHE_TABLE) */
struct dark_cache_slot {
    int8_t   temp_c;
    uint8_t  pad[3];
    uint32_t owner;
    uint32_t exp_us;
    uint8_t  rmode, size, fbid, cacheable;
};
int32_t stock_dark_cache_lookup(struct dark_cache_slot *key, int32_t cur_temp, uint32_t *slot_out);
void stock_dark_cache_commit(struct dark_cache_slot *key, uint32_t slot);
uint32_t stock_dark_cache_match(const struct dark_cache_slot *key, uint32_t slot_idx);
#ifdef M_AF_LIMIT_UNLOCK
int32_t stock_get_custom_near(void);
int32_t stock_get_custom_far(void);
#endif

/* ITCM SWI 7 (0x1E4): mask IRQ and return old CPSR; SWI 6 (0x1C8): restore CPSR.I */
static inline uint32_t hw_irq_save(void) {
    register uint32_t psr __asm__("r0");
    __asm__ volatile("svc #7" : "=r"(psr) :: "lr", "memory");
    return psr;
}

static inline void hw_irq_restore(uint32_t psr) {
    register uint32_t a __asm__("r0") = psr;
    __asm__ volatile("svc #6" : "+r"(a) :: "lr", "memory");
}

/* ITCM SWI 9: clean 16 KB D-cache by index and drain write buffer */
static inline void hw_dcache_clean(void) {
    __asm__ volatile("svc #9" ::: "lr", "memory");
}

/* ITCM SWI 10: clean + invalidate 16 KB D-cache, drain write buffer */
static inline void hw_dcache_sync(void) {
    __asm__ volatile("svc #10" ::: "lr", "memory");
}

/* ITCM SWI 15: invalidate entire 16 KB I-cache */
static inline void hw_icache_inv_all(void) {
    __asm__ volatile("svc #15" ::: "lr", "memory");
}

/* ITCM SWI 12: clean 32-byte D-cache lines over r0..r0+r1 and drain write buffer */
static inline void hw_dcache_clean_range(const void *p, uint32_t n) {
    register uint32_t a __asm__("r0") = (uintptr_t)p & ~31u;
    register uint32_t z __asm__("r1") = n + ((uintptr_t)p & 31u);
    if (n) __asm__ volatile("svc #12" : "+r"(a), "+r"(z) :: "lr", "memory");
}

/* ITCM SWI 13: clean + invalidate 32-byte D-cache lines over r0..r0+r1 and drain write buffer */
static inline void hw_dcache_clean_inv_range(const void *p, uint32_t n) {
    register uint32_t a __asm__("r0") = (uintptr_t)p & ~31u;
    register uint32_t z __asm__("r1") = n + ((uintptr_t)p & 31u);
    if (n) __asm__ volatile("svc #13" : "+r"(a), "+r"(z) :: "lr", "memory");
}

#define REG8(a)  (*(volatile uint8_t *)(a))
#define REG16(a) (*(volatile uint16_t *)(a))
#define REG32(a) (*(volatile uint32_t *)(a))

/* NVRAM block M_NV_BLOCK (persisted 0x3C4 B); +0x04..+0x13 reserved (zero defaults) */
#define NV_COLOR_PAPER (M_NV_BLOCK + 0x04u) /* 0=Auto, 1..8=papers, 9=Flat Scan, 10=Raw Negative */
#define NV_ENGINE      (M_NV_BLOCK + 0x05u) /* 0=HW fast, 1=3D spectral */
#define NV_FILL        (M_NV_BLOCK + 0x06u) /* X3 fill 0..3 */
#define NV_MINSHUTTER  (M_NV_BLOCK + 0x07u) /* 0..6 */
#define NV_PEAKCOL     (M_NV_BLOCK + 0x08u) /* [1:0]=color(0..3), [3:2]=focus ring(0..3), [5:4]=peak mode(0=always,1=mf,2=zoom), [7:6]=center mark(0..2) */
#define NV_GRAIN       (M_NV_BLOCK + 0x09u) /* 0=Off, 1=Auto, 2=Low, 3=Med, 4=High */
#define NV_HALATION    (M_NV_BLOCK + 0x0Au) /* 0=Off, 1=Auto, 2=Low, 3=Med, 4=High */
#define NV_BW_PAPER    (M_NV_BLOCK + 0x0Bu) /* 0=Auto, 1..8=papers, 9=Flat Scan, 10=Raw Negative */
#define NV_LUT_SLOT    (M_NV_BLOCK + 0x0Cu) /* 0=Auto, 1..8 */
#define NV_PEAKSENS    (M_NV_BLOCK + 0x0Du) /* [1:0]=sens(0..3), [4:2]=mf auto-enlarge(0..4), [5]=af-s priority(0=rel,1=foc), [6]=lcd wake(0=3s,1=0s) */
#define NV_ZEBRALVL    (M_NV_BLOCK + 0x0Eu) /* [2:0]=level(0..4), [4:3]=color(0..3), [5]=outer frame(0=semi,1=blk), [7:6]=usb mode(0=MSC,1=PTP,2=EOS) */
#define NV_SAVED_CROP  (M_NV_BLOCK + 0x0Fu) /* 0=Off, 1=On (crop saved JPEG to active LV aspect mask) */
#define NV_CM_EFFECT   (M_NV_BLOCK + 0x10u) /* 0=0 (1.0x), 1..5=+1..+5, 6..10=-1..-5 */
#define NV_DUOTONE_PAL (M_NV_BLOCK + 0x11u) /* 0=Auto, 1..8=DuoTone palette */
#define NV_EXIF_META   (M_NV_BLOCK + 0x12u) /* bit0=ExtEXIF(0=On,1=Off), bit1=LongExpNR(0=Auto,1=Off), bit2=Distortion(0=Off,1=On), bit3=Shutter(0=Mech,1=Elec), [7:4]=SnapFocus(0..8) */
#define NV_EXIF_META_MAX 0x8Fu
#define NV_EXTRA_FX    (M_NV_BLOCK + 0x13u) /* [1:0]=HDF(0..3), [4:2]=QuartzDate(0..4), [6:5]=Vignette(0=Off,1..3=+1..+3), bit7=Cached DFS */
#define NV_EXTRA_FX_MAX 0xF3u
#define NV_DF_NR_STOCK (M_NV_BLOCK + 0x40Bu) /* factory Dark-Frame NR override (0=Auto, 3=Off) */
#define NV_QS_SLOTS_OFF 0x108u
#define ROM_QS_SLOTS   (M_NV_DEFAULTS + NV_QS_SLOTS_OFF)

#define LV_ZOOM_ACTIVE (M_NV_BLOCK + 0x3CEu)
#define MF_SPOT_ACTIVE (M_NV_BLOCK + 0x3CFu)
#define DP2M_RLS_STATE M_RLS_STATE

#define OSD0_FB        ((uint8_t *)0xA2130000u)
#define ARGB_FB_ADDR   0xA21D8C00u
#define ARGB_FB        ((uint16_t *)ARGB_FB_ADDR)
#define SPLASH_Y_FB    ((uint8_t *)0xA2520600u)
#define GPIO_LED_REG   0x9000100Cu /* bit 4: active-high green status LED, verified on DP1M/DP2M/DP3M @ 0xA0000854 */

#define SDRAM_LV_MIN   0xA0800000u
#define SDRAM_LV_SPAN  0x0F800000u
#define QV_Y_BYTES     (640u * 426u) /* 0x42900 */
#define QV_C_BYTES     (320u * 213u) /* 0x10A40 */

#define SCREEN_LV           0x15u
#define SCREEN_QS           0x1Au
#define SCREEN_DOOM         0x21u
#define SCREEN_FOCUSING     0x22u
#define SCREEN_LV_OVERLAYS  0x23u
#define SCREEN_LV_SETTINGS  0x24u
#define SCREEN_LENS_SHUTTER 0x25u
#define SCREEN_IQ_PIPE      0x26u
#define SCREEN_FBRK         0x27u
#define SCREEN_AEL_CUSTOM   0x28u
#define SCREEN_CM_FILTER    0x29u
#define SCREEN_LUT_IMPORT   0x2Au
#define SCREEN_DISP_POWER   0x2Bu
#define SCREEN_WB           0x2Cu
#define SCREEN_WB_MEASURE   0x20u
#define FILM_MODE0          9u
#define CM_FAV_MAX          32u

struct menu_row {
    uint32_t id;
    uint32_t flags;
    uint32_t icons;
    uint32_t sid;
    uint32_t value;
    uint32_t (*get)(void);
    void (*set)(uint32_t);
    uint32_t (*extra)(void);
};

struct film_info {
    uint8_t packed;
    uint8_t paper_cls;
    uint8_t auto_paper;
    uint8_t mono;
};

struct lv_look {
    int16_t cmcm[9];
    uint8_t knots[18];
    uint8_t flags;
    uint8_t aux;
};
#define LV_CMCM    1u
#define LV_MONO_Q7 2u
#define LV_KNOTS   4u
#define LV_MCAS    8u
#define LV_TINT    16u

/* generated tables (catalog.c) */
extern const struct film_info dp2m_films[];
extern const uint32_t dp2m_film_count;
extern const struct lv_look dp2m_lv_looks[];
extern const int8_t dp2m_lv_mcas[][72];
extern const int8_t dp2m_bw_tint[8][2];
extern const int8_t dp2m_duotone_lut[8][17][2];
extern const uint16_t dp2m_effect_alpha_q8[11];
extern const uint8_t dp2m_lv_std_knots[18];
extern const char dp2m_string_pool[];
extern const uint16_t dp2m_string_off[];
extern const uint32_t dp2m_string_count;
struct zh_stock { uint16_t sid, off; };
extern const char dp2m_zh_pool[];
extern const uint16_t dp2m_zh_off[];
extern const struct zh_stock dp2m_zh_stock[];
extern const uint32_t dp2m_zh_stock_count;
static inline const char *dp2m_str_at(uint32_t i) {
    return dp2m_string_pool + dp2m_string_off[i];
}
extern const uint32_t dp2m_tv_min_q16[7];
struct menu_map { uint16_t id; uint16_t kind; const struct menu_row *rows; };
// menu tables ship packed; menus_unpack decodes them at boot into the RAM tables m_* (+ zero row)
struct menu_pack { struct menu_row *dst; const uint8_t *src; };
#define DP2M_MENU_RAM(name, n) struct menu_row name[n]
extern const struct menu_pack dp2m_menu_packs[];
extern const void *const dp2m_menu_fn[]; // get/set/extra targets for packed width code 5; [0] = NULL
void menus_unpack(void);
extern const struct menu_map dp2m_menus[];
extern const uint32_t dp2m_menu_count;
extern struct menu_row m_qs_slot_tmpl[];
extern const uint32_t dp2m_qs_slot_gs[8][2];
struct qs_copy_desc { uint16_t id; uint16_t off; };
struct qs_icon_pair { uint16_t tile; uint16_t strip; };
extern const struct qs_copy_desc dp2m_qs_copies[];
extern const struct qs_icon_pair dp2m_qs_icons[];
extern struct menu_row m_9[];

#define DP2M_SID0 672u

/* build-time patches: verified against expect then applied by the builder */
struct dp2m_hook {
    uint32_t kind;
    uint32_t site;
    const void *target;
    uint32_t expect;
};
#define HK_CALL     1
#define HK_BL       2
#define HK_WORD     3
#define HK_HALF     4
#define HK_ARM_CALL 5

#define DP2M_CAT_(a, b) a##b
#define DP2M_CAT(a, b) DP2M_CAT_(a, b)
#define DP2M_HOOK(k, s, t, e) \
    __attribute__((used, section(".dp2m.hooks"))) static const struct dp2m_hook DP2M_CAT(dp2m_hook_, __COUNTER__) = { (k), (s), (const void *)(t), (e) }
#define HOOK_CALL(site, fn, old)    DP2M_HOOK(HK_CALL, site, fn, old)
#define HOOK_BL(site, fn, stock)    DP2M_HOOK(HK_BL, site, fn, stock)
#define HOOK_WORD(site, val, stock) DP2M_HOOK(HK_WORD, site, val, stock)
#define HOOK_HALF(site, val, stock) DP2M_HOOK(HK_HALF, site, val, stock)
#define HOOK_ARM_CALL(site, fn, old) DP2M_HOOK(HK_ARM_CALL, site, fn, old)

/* hud-arm.S */
void fill_argb(uint32_t x, uint32_t y, uint32_t w, uint32_t h, uint16_t px);
void duotone_yuv420_arm(const uint8_t *y, uint8_t *cb, uint8_t *cr, const uint32_t *lut);

/* live-view YCC plane pointers & frame count written by lv_ycap_hook (hooks.S) */
struct lv_planes { uint32_t y, cb, cr, fcnt; };
extern volatile struct lv_planes lv_planes;

static inline const struct film_info *film_of(uint32_t cm) {
    return (cm - FILM_MODE0 < dp2m_film_count) ? &dp2m_films[cm - FILM_MODE0] : 0;
}

static inline uint32_t neg_paper_val(const struct film_info *f) {
    if (!f) return 0u;
    if (f->paper_cls == 1u) return REG8(NV_COLOR_PAPER);
    if (f->paper_cls == 2u) return REG8(NV_BW_PAPER);
    return 0u;
}

static inline uint32_t neg_no_paper(uint32_t cm) {
    uint32_t p = neg_paper_val(film_of(cm));
    return p == 9u || p == 10u;
}

static inline uint32_t neg_raw_mode(uint32_t cm) {
    return neg_paper_val(film_of(cm)) == 10u;
}

/* labels.c */
const struct icon *label_icon(uint32_t id);
uint32_t osd_map(uint32_t cm);
uint32_t app_get_ms(void);

/* expcomp.c */
const char *ev_osd_str(int32_t idx, uint32_t *warn);

/* lv.c */
void lv_mark_ready(void);

/* ui.c */
uint32_t packed_cm(uint32_t cm);
uint32_t paper_auto_off(void);
const struct menu_row *menu_lookup(uint32_t id);
const struct menu_row *qs_slot_table(uint32_t k);

/* nvram.c */
void df_nr_sync(void);
uint32_t qs_slot_valid(uint32_t v);
void qs_sanitize_nv(uint8_t *nv_base);
uint32_t nv_get_peak_mode(void);
uint32_t nv_get_peakcol(void);
uint32_t nv_get_peaksens(void);
void nv_set_peaksens(uint32_t v);
uint32_t nv_get_zebralvl(void);
uint32_t nv_get_outer_frame(void);
uint32_t nv_get_zebra_col(void);
uint32_t nv_get_center_mark(void);
void nv_set_center_mark(uint32_t v);
uint32_t nv_get_lcd_wake(void);
void nv_set_lcd_wake(uint32_t v);
uint32_t nv_get_usb_mode(void);
void nv_set_usb_mode(uint32_t v);
uint32_t nv_get_lens_dist(void);
void nv_set_lens_dist(uint32_t v);
uint32_t nv_get_shutter_type(void);
void nv_set_shutter_type(uint32_t v);
uint32_t nv_get_snap_focus(void);
void nv_set_snap_focus(uint32_t v);
uint32_t nv_get_long_exp_nr(void);
uint32_t nv_get_focus_ring(void);
uint32_t nv_get_mf_enlarge(void);
uint32_t nv_get_af_priority(void);
uint32_t nv_get_cm_effect(void);
void nv_set_cm_effect(uint32_t v);

/* qs.c */
void qs_idle_poll(void);
void ael_idle_poll(void);
void ael_leave_lv(void);

/* hud.c */
extern volatile uint8_t lv_hud_pace;
void hud_qs_preview(void);
void hud_qs_clear(void);
void lv_hud_commit_done(void);
void lv_hud_stop(void);
void lv_hud_frame_notify(uint32_t fcnt);

/* submenu.c */
void sub_nav_exit(uint32_t ev);
uint32_t focus_screen_open(void);
uint32_t focus_screen(uint32_t msg, uint32_t arg);
uint32_t overlay_screen_open(void);
uint32_t overlay_screen(uint32_t msg, uint32_t arg);
uint32_t lens_shutter_screen_open(void);
uint32_t lens_shutter_screen(uint32_t msg, uint32_t arg);
uint32_t iq_screen_open(void);
uint32_t iq_screen(uint32_t msg, uint32_t arg);
uint32_t fbrk_screen_open(void);
uint32_t fbrk_screen(uint32_t msg, uint32_t arg);
uint32_t ael_custom_screen_open(void);
uint32_t ael_custom_screen(uint32_t msg, uint32_t arg);
uint32_t lv_settings_screen_open(void);
uint32_t lv_settings_screen(uint32_t msg, uint32_t arg);
uint32_t disp_power_screen_open(void);
uint32_t disp_power_screen(uint32_t msg, uint32_t arg);

/* wb.c & wbmenu.c: cs.wb[] = Kelvin / 100 - WB_K0, G/M & A/B -9..+9 (+ = magenta / blue), source (1 = Kelvin) */
enum { WB_K, WB_GM, WB_AB, WB_SRC };
#define WB_K0    55
#define WB_K_MIN (27 - WB_K0)
#define WB_K_MAX (90 - WB_K0)
void wb_sync(void);
void wb_push(void);
uint32_t wb_screen_open(void);
uint32_t wb_screen(uint32_t msg, uint32_t arg);

/* lutimp.c & cmfav.c */
void li_frame(uint32_t lang, uint32_t title, uint32_t guide);
uint32_t lutimp_open(void);
uint32_t lutimp_screen(uint32_t msg, uint32_t arg);
const struct menu_row *cm_filtered_table(void);
uint32_t cm_filter_screen_open(void);
uint32_t cm_filter_screen(uint32_t msg, uint32_t arg);

/* shutter.c, focus.c, & longexp.c */
extern const uint8_t dp2m_av_f10[16];
void shutter_boot_sync(void);
uint32_t es_fast_active(void);
uint32_t cap_ring_get_dr(const uint8_t *meta, uint32_t iso);
int8_t cap_ring_get_roll(const uint8_t *meta);
void tv_clamp_for_mech(void);
void cached_dfs_invalidate(void);
uint32_t long_exp_active_idx(void);
void long_exp_clear(void);
void long_exp_dial_dec(void);
uint32_t long_exp_dial_inc(void);
const void *tv_osd_entry(uint32_t tv_idx, const void *stock_tbl);
uint16_t long_exp_secs_for(uint32_t idx);
void lexp_save_exif_rat(uint8_t *out);

/* tools.c */
int8_t auto_horizon_sample_roll_q(void);
void ettr_reset(void);
int32_t ettr_get_trim_q16(void);
int32_t ettr_step_hist(const uint32_t *hist256);
uint32_t fbrk_start_now(void);
uint32_t fbrk_get_armed(void);
void fbrk_set_armed(uint32_t v);
void fbrk_on_lv(void);
void fbrk_leave_lv(void);
uint32_t fbrk_s2_intercept(void);

/* custom.c */
uint32_t qs_ext_get(uint32_t i);
extern uint32_t (*const qs_ext_get_fn[8])(void);
extern void (*const qs_ext_set_fn[8])(uint32_t);
uint32_t iq_pipe_word(void);
uint32_t iq_get_chroma_nr(void);
void iq_set_chroma_nr(uint32_t v);
uint32_t iq_get_luma_nr(void);
void iq_set_luma_nr(uint32_t v);
uint32_t iq_get_sharp_mode(void);
void iq_set_sharp_mode(uint32_t v);
uint32_t iq_get_dr_mode(void);
void iq_set_dr_mode(uint32_t v);
uint32_t iq_get_dr_level(void);
uint32_t iq_get_dr_fit(void);
uint32_t iq_dr_params(void);
uint32_t iq_get_dr_knee(void);
void iq_set_dr_knee(uint32_t v);
uint32_t iq_get_dr_shape(void);
void iq_set_dr_shape(uint32_t v);
uint32_t iq_get_dr_limit(void);
void iq_set_dr_limit(uint32_t v);
uint32_t iq_get_auto_horizon(void);
void iq_set_auto_horizon(uint32_t v);
uint32_t iq_get_hl_protect(void);
void iq_set_hl_protect(uint32_t v);
uint32_t iq_get_long_exp(void);
void iq_set_long_exp(uint32_t v);
uint32_t iq_get_mf_dof(void);
void iq_set_mf_dof(uint32_t v);
uint32_t iq_get_night_lv(void);
void iq_set_night_lv(uint32_t v);
uint32_t iq_get_fbrk_step(void);
void iq_set_fbrk_step(uint32_t v);
uint32_t iq_get_fbrk_count(void);
void iq_set_fbrk_count(uint32_t v);
uint32_t iq_get_fbrk_dir(void);
void iq_set_fbrk_dir(uint32_t v);
uint32_t iq_get_pocket_lock(void);
void iq_set_pocket_lock(uint32_t v);
uint32_t iq_get_x3f_compat(void);
void iq_set_x3f_compat(uint32_t v);
uint32_t iq_get_qs_cap_pos(void);
void iq_set_qs_cap_pos(uint32_t v);
uint32_t iq_get_mute_dial(void);
void iq_set_mute_dial(uint32_t v);
void dial_emu_poll(void);
uint32_t iq_get_aspect(void);
void iq_set_aspect(uint32_t v);
uint32_t iq_get_level(void);
void iq_set_level(uint32_t v);
uint32_t iq_peaking_on(void);
void iq_set_peaking_on(uint32_t v);
uint32_t iq_get_peak_level(void);
void iq_set_peak_level(uint32_t v);
uint32_t iq_get_peaking(void);
void iq_set_peaking(uint32_t v);
uint32_t iq_get_meter(void);
void iq_set_meter(uint32_t v);
uint32_t ael_get_tap(void);
void ael_set_tap(uint32_t v);
uint32_t ael_get_hold(void);
void ael_set_hold(uint32_t v);
uint32_t cm_row_enabled(uint32_t idx);
void cm_row_toggle(uint32_t idx);
void cm_mask_get(uint32_t *lo, uint32_t *hi);
const uint8_t *cm_fav_list(void);
uint8_t *cm_fav_buf(void);
int8_t *wb_cfg(void);

/* ptp.c & eos.c */
uint32_t crc32_update(uint32_t crc, const uint8_t *p, uint32_t n);
void eos_reset_session(uint32_t full);
void eos_notify_captured(void);
uint32_t eos_try_get_object_info(uint32_t handle, uint32_t *rc_out);
uint32_t eos_try_get_object(uint32_t handle, uint32_t *rc_out);
uint32_t eos_try_get_partial_object(uint32_t handle, uint32_t off, uint32_t max_len, uint32_t *rc_out);
uint32_t ptp_eos_dispatch(uint8_t *tx, uint16_t op, uint32_t p1);
uint32_t ptp_get_storage_info_hook(void);
uint32_t ptp_get_object_info_hook(void);
uint32_t ptp_get_object_hook(void);
uint32_t ptp_get_partial_object_hook(void);
uint32_t ptp_send_obj_info(uint16_t fmt, uint32_t size, uint32_t parent, uint16_t assoc, const char *name);
void ptp_tx_send_ok(uint8_t *tx, uint32_t len);
int32_t ptp_recv_into(uint8_t *buf, uint32_t max_len);
void ptp_m5_service(uint8_t *tx, uint32_t sub, uint32_t p2, uint32_t p3);
uint32_t m5svc_no_shots(void);
uint32_t m5svc_version(void *ver);
uint32_t usb_get_le32(const uint8_t *p);
uint8_t *usb_put_le32(uint8_t *p, uint32_t v);

/* exif.c */
#define EXIF_TEXT  __attribute__((section(".exif_text")))
#define EXIF_NOINL __attribute__((section(".exif_text"), noinline))
void exif_snap_record(const uint8_t *meta, uint32_t cm, uint32_t packed_fx);
uint32_t exif_prepare(uint8_t *job, uint32_t allow_tail);
void exif_restore(uint32_t mode);

#endif /* !__ASSEMBLER__ */
#endif
