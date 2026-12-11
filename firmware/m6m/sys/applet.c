// standalone D2AP SD applet loader (DOOM)
#include "dp2m.h"
#include "applet.h"

#define PSAVE_DOOM_MASK 0x40000000u /* power-save inhibit bit */
#define DOOM_MBX_UI     0x11
#define DOOM_MPF_UI     0x10

static struct {
    dp2m_app_entry_fn entry;
    uint8_t dial_prev;
    uint8_t rls_inherit; /* release lines already active when DOOM opened */
} app_rt;

static void app_present_argb(void) {
    hw_dcache_clean();
    stock_flush_rect(0, 0, 640, 480);
    stock_argb_commit();
}

uint32_t app_get_ms(void) {
    uint32_t buf[3];
    uint64_t *tp = (uint64_t *)(((uintptr_t)buf + 7u) & ~7u);
    *tp = 0u;
    stock_get_tim(tp);
    return *tp ? (uint32_t)*tp : REG32(M_TICK_FALLBACK);
}

static void app_sleep_ms(uint32_t ms) {
    if (ms) stock_dly_tsk(ms);
}

static int32_t app_mdf_read(int32_t fd, void *buf, uint32_t len, uint32_t *got) {
    hw_dcache_sync();
    int32_t rc = stock_mdf_read(fd, buf, len, got);
    hw_dcache_sync();
    return rc;
}

static void app_poll_input(struct dp2m_input_snapshot *out) {
    uint32_t k0 = REG32(M_KEY0);
    uint32_t sw = REG32(M_SW28);
    uint32_t dial = REG8(M_DIAL);
    uint32_t mask = 0u;
    for (uint32_t k = 0u; k < 12u; k++) {
        if (((k0 >> (30u - 2u * k)) & 3u) != 0u)
            mask |= (1u << k);
    }
    uint32_t rls = dp2m_release_sources();
    app_rt.rls_inherit &= (uint8_t)rls;
    if ((rls & ~(uint32_t)app_rt.rls_inherit) != 0u)
        mask |= DP2M_BTN_SHUTTER;

    int32_t d_delta = 0;
    if (dial >= 1u && dial <= 3u) {
        uint32_t prev = app_rt.dial_prev;
        if (prev >= 1u && prev <= 3u && dial != prev) {
            uint32_t cw = (prev == 3u) ? 1u : (prev + 1u);
            d_delta = (dial == cw) ? 1 : -1;
        }
        app_rt.dial_prev = (uint8_t)dial;
    }

    out->held_mask = mask;
    out->dial_delta = d_delta;
    out->accel_x = (int8_t)stock_accel_x();
    out->accel_y = (int8_t)stock_accel_y();
    out->raw_key0 = k0;
    out->raw_sw28 = sw;
    out->raw_dial = dial;
}

static void app_input_reset(void) {
    app_rt.dial_prev = REG8(M_DIAL);
    app_rt.rls_inherit = (uint8_t)dp2m_release_sources();
}

static struct dp2m_app_api app_api_tbl __attribute__((section(".qsmenu.app_rw"))) = {
    .abi_ver = DP2M_APP_ABI_VER,
    .argb_fb = ARGB_FB,
    .present_argb = app_present_argb,
    .get_ms = app_get_ms,
    .sleep_ms = app_sleep_ms,
    .poll_input = app_poll_input,
    .malloc_fn = stock_malloc,
    .calloc_fn = stock_calloc,
    .realloc_fn = stock_realloc,
    .free_fn = stock_free,
    .mdf_open = stock_mdf_open,
    .mdf_read = app_mdf_read,
    .mdf_lseek = stock_mdf_lseek,
    .mdf_fstat = stock_mdf_fstat,
    .mdf_close = stock_mdf_close,
};

// returns 0 once DOOM.BIN is loaded & INIT succeeds, -1 otherwise
static int32_t doom_try_load_app(uint32_t autonomous) {
    int32_t fd = stock_mdf_open("I:\\DOOM.BIN", 0u, 0u);
    if (fd < 0) fd = stock_mdf_open("D:\\DOOM.BIN", 0u, 0u);
    if (fd < 0) return -1;

    struct dp2m_app_hdr hdr;
    uint32_t got = 0u;
    if (app_mdf_read(fd, &hdr, sizeof(hdr), &got) != 0 || got != sizeof(hdr) ||
        hdr.magic != DP2M_APP_MAGIC || hdr.abi_ver != DP2M_APP_ABI_VER ||
        hdr.load_va != DP2M_APP_LOAD_VA || hdr.image_size < sizeof(hdr) ||
        hdr.image_size > (DP2M_APP_LIMIT_VA - DP2M_APP_LOAD_VA) ||
        hdr.bss_end < hdr.load_va + hdr.image_size || hdr.bss_end > DP2M_APP_LIMIT_VA ||
        (hdr.entry_va & ~1u) < hdr.load_va || (hdr.entry_va & ~1u) >= hdr.load_va + hdr.image_size) {
        stock_mdf_close(fd);
        return -1;
    }

    uint32_t pos = 0u;
    if (stock_mdf_lseek(fd, 0, 0u, &pos) != 0) {
        stock_mdf_close(fd);
        return -1;
    }

    uint8_t *dst = (uint8_t *)(uintptr_t)hdr.load_va;
    uint32_t rem = hdr.image_size;
    while (rem > 0u) {
        uint32_t chunk = rem > 65536u ? 65536u : rem;
        got = 0u;
        if (app_mdf_read(fd, dst, chunk, &got) != 0 || got == 0u || got > chunk) {
            stock_mdf_close(fd);
            return -1;
        }
        dst += got;
        rem -= got;
    }
    stock_mdf_close(fd);

    uint32_t bss_len = hdr.bss_end - (hdr.load_va + hdr.image_size);
    if (bss_len) memset((void *)(uintptr_t)(hdr.load_va + hdr.image_size), 0, bss_len);

    hw_dcache_sync();
    hw_icache_inv_all();

    app_input_reset();
    dp2m_app_entry_fn entry = (dp2m_app_entry_fn)(uintptr_t)hdr.entry_va;
    app_api_tbl.is_autonomous = autonomous;
    if (entry(&app_api_tbl, DP2M_APP_INIT, 0u) != 0) return -1;
    app_rt.entry = entry;
    return 0;
}

static void doom_clear_planes(void) {
    stock_argb_clear();
    stock_argb_commit();
    stock_osd_clear();
    stock_osd_commit();
}

static void doom_shutdown_app_if_active(void) {
    if (app_rt.entry) {
        app_rt.entry(&app_api_tbl, DP2M_APP_SHUTDOWN, 0u);
        app_rt.entry = 0;
    }
}

static void doom_draw_notice(void) {
    static const uint16_t r0[4] = { 20u, 200u, 600u, 40u };
    static const uint16_t r1[4] = { 20u, 248u, 600u, 32u };
    fill_argb(0u, 0u, 640u, 480u, 0x111Fu);
    app_present_argb();
    stock_osd_clear();
    stock_text(0u, "DOOM.BIN OR WAD ERROR", -1, 32u, 6u, 1u, 1u, r0, 0x22u, 0u);
    stock_text(0u, "COPY BOTH TO THE CARD", -1, 24u, 5u, 1u, 1u, r1, 0x22u, 0u);
    stock_osd_commit();
}

// drain UI MBX so MPF never starves & power-off (type 6) breaks out immediately
static int doom_poll_ui_mbx(void **sys_msg, int app_active) {
    int should_exit = 0;
    void *msg = 0;
    while (stock_prcv_mbx(DOOM_MBX_UI, &msg) == 0 && msg) {
        int8_t mtype = *(const int8_t *)((const uint8_t *)msg + 8);
        uint32_t marg = *(const uint32_t *)((const uint8_t *)msg + 12);
        if (mtype == 6) {
            if (*sys_msg == 0) *sys_msg = msg;
            else stock_rel_mpf(DOOM_MPF_UI, msg);
            should_exit = 1;
        } else {
            stock_rel_mpf(DOOM_MPF_UI, msg);
            if (mtype == 5 && (marg == 0x0Cu || (!app_active && marg == 0x06u)))
                should_exit = 1;
        }
        msg = 0;
    }
    return should_exit;
}

// hold notice until timeout or a fresh button press
static void doom_notice_wait(void **sys_msg) {
    doom_draw_notice();
    app_input_reset();
    uint32_t prev_held = 0xFFFFFFFFu;
    for (uint32_t i = 0u; i < 150u; i++) {
        if (doom_poll_ui_mbx(sys_msg, 0)) break;
        struct dp2m_input_snapshot inp;
        app_poll_input(&inp);
        if (inp.held_mask & ~prev_held) break;
        prev_held = inp.held_mask;
        app_sleep_ms(33u);
    }
}

static void doom_hw_exit_to_lv(void *sys_msg) {
    stock_psave_release(PSAVE_DOOM_MASK);
    // sync SW28 & key edge snapshots so changes during DOOM never replay in LV
    REG32(M_SW28_SNAP) = REG32(M_SW28);
    REG32(M_KEY0_SNAP) = REG32(M_KEY0);
    doom_poll_ui_mbx(&sys_msg, 1);
    doom_clear_planes();
    if (sys_msg) stock_snd_mbx(DOOM_MBX_UI, sys_msg);
    else stock_screen_goto(SCREEN_LV);
}

static void doom_leave_to_lv(void) {
    doom_shutdown_app_if_active();
    doom_clear_planes();
    stock_screen_goto(SCREEN_LV);
}

// screen vtable handler & launcher share one section so --gc-sections ties liveness to doom_open
__attribute__((section(".applet.text.doom")))
uint32_t doom_screen(uint32_t msg, uint32_t arg) {
    uint16_t tid = 0u;
    stock_get_tid(&tid);
    uint32_t autonomous = (tid != 0u) ? 1u : 0u;

    if (msg == 4u) {
        if (arg == 0u || arg == 1u) {
            stock_osd_clear();
            stock_osd_commit();
            if (autonomous) {
                void *sys_msg = 0;
                stock_psave_inhibit(PSAVE_DOOM_MASK);
                if (doom_try_load_app(1u) == 0) {
                    while (!doom_poll_ui_mbx(&sys_msg, 1) &&
                           app_rt.entry(&app_api_tbl, DP2M_APP_STEP, 0u) == 0) {}
                    doom_shutdown_app_if_active();
                } else {
                    doom_notice_wait(&sys_msg);
                }
                doom_hw_exit_to_lv(sys_msg);
                return 0u;
            }
            if (doom_try_load_app(0u) != 0) doom_draw_notice();
        } else if (arg == 3u && app_rt.entry) {
            if (app_rt.entry(&app_api_tbl, DP2M_APP_STEP, 0u) != 0)
                doom_leave_to_lv();
        }
        return 0u;
    }

    if (msg == 3u) {
        doom_shutdown_app_if_active();
        doom_clear_planes();
        return 0u;
    }

    if (msg == 5u) {
        if (!app_rt.entry || app_rt.entry(&app_api_tbl, DP2M_APP_STEP, arg) != 0)
            doom_leave_to_lv();
    }
    return 0u;
}

__attribute__((section(".applet.text.doom")))
uint32_t doom_open(void) {
    stock_screen_post(1u, SCREEN_DOOM);
    return 0u;
}
