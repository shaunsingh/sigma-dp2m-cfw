// 4-bank QS menu, Custom QS, Picture Settings filter slider, & AEL custom remap
#include "dp2m.h"
#include "catalog.h"

#define QS_IDLE_MS   1800u

static uint8_t cqs_ext_ready;
static struct menu_row cqs_ext_rows[2][5];

static struct {
    volatile uint8_t detail; /* 0 = overview, 1 = live preview strip */
    volatile uint8_t hidden;
    uint8_t hud_active;
    volatile uint8_t restore_armed;
    volatile uint32_t hide_ms;
    uint8_t bank;
    uint8_t slot[4];
} qs_ui;

static struct {
    volatile uint8_t held;
    volatile uint8_t dialed;
    volatile uint8_t toast_on;
    volatile uint8_t tap_pending;
    volatile uint8_t toast_expire;
    uint8_t toast_lang;
    volatile uint32_t toast_ms;
    char toast_buf[52];
} ael_st;

static struct {
    volatile uint8_t  held;
    volatile uint8_t  used;
    volatile uint8_t  sticky;
    volatile uint8_t  pill_expire;
    volatile uint8_t  drawn;
    volatile uint32_t press_ms;
} dial_st;

static struct {
    uint8_t synced;
    uint8_t orig;
    uint8_t cur;
} pic_eff;

static const uint8_t qs_slot_to_k[4] = { 3u, 1u, 2u, 0u }; /* Up, Left, Right, Down */
static const uint8_t qs_accent[4]    = { 0x27u, 0x33u, 0x34u, 0x2Bu }; /* Blue, Orange, Green, Red */

static uint32_t qs_slot_get_raw(uint32_t bank, uint32_t slot) {
    uint32_t k = bank * 4u + qs_slot_to_k[slot];
    return k < 8u ? ((uint32_t (*)(void))dp2m_qs_slot_gs[k][0])() : qs_ext_get(k - 8u);
}

static uint32_t qs_slot_menu_id(uint32_t bank, uint32_t slot) {
    return qs_slot_get_raw(bank, slot) & ~MENU_QS_COPY;
}

static uint32_t qs_is_hud_item(uint32_t id) {
    return id == M_MENU_GRID || id == MENU_ASPECT || id == MENU_LEVEL ||
           id == MENU_PEAKSENS || id == MENU_PEAK_ON || id == MENU_EXPOSURE_HUD ||
           id == MENU_PEAK_MODE;
}

static uint32_t qs_is_preview_item(uint32_t id) {
    return id == 0x06u || id == 0x09u || id == 0x0Au || id == 0x0Bu ||
           id == 0x0Cu || id == MENU_PAPER || id == MENU_CM_EFFECT || qs_is_hud_item(id);
}

static const struct icon *qs_slot_icon(uint32_t bank, uint32_t slot) {
    const struct menu_row *r = qs_slot_table(bank * 4u + qs_slot_to_k[slot]);
    if (!r) return 0;
    int32_t idx = stock_menu_cur_idx(r);
    if (idx < 0 || !r[idx].id) return 0;
    return stock_icon(r[idx].flags & 0xFFFFu);
}

static const struct icon *qs_bank_icon(uint32_t bank) {
    return stock_icon(ICON_LABEL_MODE + (SID_QS1 - DP2M_SID0) + (bank & 3u));
}

static __attribute__((noinline)) void qs_draw_slot_icon(uint32_t bank, uint32_t slot) {
    const struct icon *ic = qs_slot_icon(bank, slot);
    if (ic) stock_osd_blit(ic->data, 12, 439, ic->w, ic->h, 0xC8u, 0xB9u, 1u, 1u);
}

static __attribute__((noinline)) uint32_t cm_effect_to_pos(uint32_t v) {
    return v <= 5u ? 5u + v : v <= 10u ? 10u - v : 5u;
}

static __attribute__((noinline)) uint32_t pos_to_cm_effect(uint32_t pos) {
    return pos >= 5u ? pos - 5u : 10u - pos;
}

// 11-step (-1.0..±0.0..+1.0) slider ticks, pointer icon 0x95 & value text shared by Picture Settings & QS
static void draw_effect_slider(
    int32_t x0, int32_t y_bot, uint32_t cur, uint32_t orig, uint32_t mark_col, uint16_t vx, uint16_t vy) {
    static const char vals[] = "-1.0-0.8-0.6-0.4-0.2$0.0+0.2+0.4+0.6+0.8+1.0";
    for (uint32_t i = 0; i <= 10u; i++) {
        uint32_t th = (i == 5u) ? 26u : 18u;
        uint16_t t[4] = { (uint16_t)(x0 + (int32_t)(i * 18u)), (uint16_t)(y_bot - (int32_t)th), 4u, (uint16_t)th };
        uint32_t c = (i == orig) ? mark_col : 0xC8u;
        stock_osd_rect(t, c, c, 0u);
    }
    const struct icon *pt = stock_icon(0x95u);
    if (pt) {
        int32_t py = y_bot - ((cur == 5u) ? 26 : 18) - (int32_t)pt->h - 2;
        stock_osd_blit(pt->data, x0 - 5 + (int32_t)(cur * 18u), py, pt->w, pt->h, 0xC8u, 0xB9u, 1u, 1u);
    }
    uint16_t vr[4] = { vx, vy, 70u, 40u };
    stock_text(0u, vals + cur * 4u, 4, 40u, 3u, 1u, 1u, vr, 0x1004u, 1u);
}

static void qs_draw_tab_lines(uint32_t bank) {
    static const uint8_t hi[4]  = { 0x27u, 0x33u, 0x35u, 0x2Bu };
    static const uint8_t lo[4]  = { 0x26u, 0x32u, 0x34u, 0x2Au };
    static const uint8_t dhi[4] = { 0x25u, 0x31u, 0x34u, 0x29u };
    static const uint8_t dlo[4] = { 0x24u, 0x30u, 0x02u, 0x28u };
    for (uint32_t i = 0; i < 4u; i++) {
        uint32_t act = (i == bank);
        uint32_t c0 = act ? hi[i] : dhi[i];
        uint32_t c1 = act ? lo[i] : dlo[i];
        uint16_t r0[4] = { (uint16_t)(i * 160u), 428u, 160u, 2u };
        uint16_t r1[4] = { (uint16_t)(i * 160u), 430u, 160u, 2u };
        stock_osd_rect(r0, c0, c0, 0u);
        stock_osd_rect(r1, c1, c1, 0u);
    }
}

static __attribute__((noinline)) void qs_draw_effect_slider(uint32_t bank, uint32_t slot) {
    stock_qs_draw_bar_bg(0u, 0u);
    if (!qs_ui.detail) qs_draw_tab_lines(bank & 3u);
    qs_draw_slot_icon(bank, slot);
    uint32_t pos = cm_effect_to_pos(REG8(NV_CM_EFFECT));
    draw_effect_slider(210, 470, pos, pos, qs_accent[bank & 3u], 424u, 434u);
}

// borderless right-edge 4-slot d-pad guide beside live view (x=550..639, y=92..332)
static __attribute__((noinline)) void qs_draw_dpad_bar(uint32_t bank, uint32_t slot) {
    uint32_t accent = qs_accent[bank & 3u];
    for (uint32_t i = 0; i < 4u; i++) {
        int32_t y0 = (int32_t)(92u + i * 62u);
        uint32_t act = (i == slot);
        uint32_t fg = act ? 0xC8u : 0xA8u;
        uint32_t bg = act ? 0xB9u : 0x99u;
        const struct icon *ar = stock_icon(REG32(M_QS_STATE + 0x9Cu + i * 4u) & 0xFFFFu);
        if (ar) {
            int32_t ax = 558 + (int32_t)((20u - ar->w) >> 1);
            int32_t ay = y0 + (int32_t)((54u - ar->h) >> 1);
            stock_osd_blit(ar->data, ax, ay, ar->w, ar->h, fg, bg, 1u, 1u);
        }
        const struct icon *ic = qs_slot_icon(bank, i);
        if (ic) {
            int32_t iy = y0 + (int32_t)((54u - ic->h) >> 1);
            stock_osd_blit(ic->data, 584, iy, ic->w, ic->h, fg, bg, 1u, 1u);
        }
        if (act) {
            uint16_t bar[4] = { 634u, (uint16_t)y0, 6u, 54u };
            stock_osd_rect(bar, accent, accent, 0u);
        }
    }
}

static __attribute__((noinline)) void qs_draw_mini_cross(uint32_t bank, uint32_t slot) {
    static const uint16_t pos[4][2] = {
        { 604, 438 }, { 594, 448 }, { 614, 448 }, { 604, 458 },
    };
    uint32_t accent = qs_accent[bank & 3u];
    for (uint32_t i = 0; i < 4u; i++) {
        uint16_t b[4] = { (uint16_t)(pos[i][0] - 1u), (uint16_t)(pos[i][1] - 1u), 10u, 10u };
        uint16_t r[4] = { pos[i][0], pos[i][1], 8u, 8u };
        stock_osd_rect(b, 0xC8u, 0xC8u, 0u);
        uint32_t fill = (i == slot) ? accent : 0xB9u;
        stock_osd_rect(r, fill, fill, 0u);
    }
}

// 4-bank slot lookup: explicit page != 0 honors direct calls; Screen 0x1A keeps page == 0 and routes via qs_ui.bank
const struct menu_row *qs_slot_rows_hook(uint32_t page, uint32_t slot) {
    uint32_t bank = page ? page : (uint32_t)(qs_ui.bank & 3u);
    if (bank > 3u || slot > 3u) return 0;
    return stock_get_menu_table(qs_slot_get_raw(bank, slot) & 0xFFFFu);
}
HOOK_HALF(M_QS_SLOT_ROWS, 0xB510u, 0x0002u);
HOOK_BL(M_QS_SLOT_ROWS + 2u, qs_slot_rows_hook, 0x2000B510u);
HOOK_HALF(M_QS_SLOT_ROWS + 6u, 0xBD10u, 0x2A00u);

// center D-pad cross icon table lookup in Screen 0x1A -> active bank's slot table
const struct menu_row *qs_center_cfg_table(uint32_t cfg_id) {
    uint32_t k = cfg_id - M_MENU_QS_SLOT0;
    if (k < 4u) k += (uint32_t)(qs_ui.bank & 3u) * 4u;
    return k < 16u ? qs_slot_table(k) : stock_get_menu_table(cfg_id);
}
HOOK_CALL(M_QS_CENTER_CFG_HOOK, qs_center_cfg_table, M_MENU_GET_OLD);

// 4-bank tab bar (QS1 Blue | QS2 Orange | QS3 Green | QS4 Red) replacing stock 2-tab bar
void qs_draw_page_tabs_hook(void) {
    uint32_t bank = (uint32_t)(qs_ui.bank & 3u);
    stock_osd_rect((const uint16_t *)(M_QS_STATE + 0x0Cu), 0x15u, 0x15u, 0u);
    stock_osd_rect((const uint16_t *)(M_QS_STATE + 0x14u), 0x0Fu, 0x0Fu, 0u);
    qs_draw_tab_lines(bank);
    for (uint32_t i = 0; i < 4u; i++) {
        uint32_t act = (i == bank);
        const struct icon *ic = qs_bank_icon(i);
        if (ic) {
            int32_t ix = (int32_t)(i * 160u) + (int32_t)((160u - ic->w) >> 1);
            int32_t iy = 391 + (int32_t)((35u - ic->h) >> 1);
            stock_osd_blit(ic->data, ix, iy, ic->w, ic->h, act ? 0xC8u : 0xA8u, act ? 0xB9u : 0x99u, 1u, 1u);
        }
    }
}
HOOK_CALL(M_QS_TABS_HOOK, qs_draw_page_tabs_hook, M_QS_TABS_EXPECT);

void qs_idle_poll(void) {
    if (!qs_ui.restore_armed) return;
    if (!qs_ui.hidden) {
        qs_ui.restore_armed = 0u;
        return;
    }
    if ((uint32_t)(app_get_ms() - qs_ui.hide_ms) >= QS_IDLE_MS) {
        qs_ui.restore_armed = 0u;
        qs_ui.detail = 0u;
        stock_screen_post(4u, 2u);
    }
}

void qs_key_hook(uint32_t key) {
    uint32_t bank = qs_ui.bank & 3u;
    if (key == 9u) {
        qs_ui.slot[bank] = (uint8_t)REG16(M_QS_STATE + 8u);
        bank = (bank + 1u) & 3u;
        qs_ui.bank = (uint8_t)bank;
        REG16(M_QS_STATE + 4u) = 1u; /* stock bics 1, page -> stores 0 */
        REG16(M_QS_STATE + 6u) = 0u;
        REG16(M_QS_STATE + 8u) = qs_ui.slot[bank];
        qs_ui.restore_armed = 0u;
        qs_ui.detail = 0u;
        stock_qs_key_handler(9u);
        return;
    }
    REG16(M_QS_STATE + 4u) = 0u;
    if (key == 0x20u || key == 0x40u) {
        uint32_t slot = REG16(M_QS_STATE + 8u);
        if (qs_is_preview_item(qs_slot_menu_id(bank, slot))) {
            qs_ui.hide_ms = app_get_ms();
            qs_ui.detail = 1u;
            qs_ui.restore_armed = 1u;
        } else {
            qs_ui.restore_armed = 0u;
            qs_ui.detail = 0u;
        }
    } else if (key >= 2u && key <= 5u) {
        qs_ui.restore_armed = 0u;
        qs_ui.detail = 0u;
    }
    stock_qs_key_handler(key);
    qs_ui.slot[bank] = (uint8_t)REG16(M_QS_STATE + 8u);
}
HOOK_CALL(M_QS_KEY_HOOK, qs_key_hook, M_QS_KEY_EXPECT);

void qs_close_hook(uint32_t arg) {
    qs_ui.restore_armed = 0u;
    if (qs_ui.hud_active) {
        hud_qs_clear();
        qs_ui.hud_active = 0u;
    }
    qs_ui.hidden = 0u;
    qs_ui.detail = 0u;
    dial_st.drawn = 0u;
    stock_qs_close_sub(arg);
}
HOOK_CALL(M_QS_CLOSE_HOOK, qs_close_hook, M_QS_CLOSE_EXPECT);

#define QS_CAP_LANG 7u

static const char *qs_cur_str(const struct menu_row *t, uint32_t lang) {
    if (!t) return 0;
    int32_t idx = stock_menu_cur_idx(t);
    if (idx < 0 || !t[idx].id) return 0;
    uint32_t sid = t[idx].sid >> 16;
    const char *str = sid ? stock_ui_string(sid, lang) : 0;
    return str && *str ? str : 0;
}

static char *ael_append(char *p, char *end, const char *s) {
    if (!s) return p;
    while (*s && p < end) *p++ = *s++;
    return p;
}

static __attribute__((noinline)) uint32_t qs_fmt_pair(char *buf, uint32_t cap, const char *name, const char *val) {
    char *end = buf + cap - 1u;
    char *p = ael_append(buf, end, name);
    if (val && *val) {
        if (p != buf) p = ael_append(p, end, ": ");
        p = ael_append(p, end, val);
    }
    *p = 0;
    return (uint32_t)(p - buf);
}

// focused QS slot caption: 0 Auto (Chinese -> Below Cross, others Off), 1 Below Cross, 2 Lower Left, 3 Upper Left
static const uint16_t qs_cap_geo[3][4] = {
    { 150u, 358u, 340u, 32u },
    { 6u, 318u, 224u, 64u },
    { 6u, 8u, 224u, 64u },
};

static void dial_draw_pill(void);

static __attribute__((noinline)) void qs_draw_caption(uint32_t bank, uint32_t slot) {
    dial_draw_pill();
    uint32_t pos = iq_get_qs_cap_pos();
    uint32_t lang = stock_get_lang();
    if (pos == 0u) {
        if (lang != QS_CAP_LANG) return;
        pos = 1u;
    }
    const char *name = qs_cur_str(qs_slot_table(bank * 4u + qs_slot_to_k[slot]), lang);
    const char *val = qs_cur_str(stock_get_menu_table(qs_slot_get_raw(bank, slot) & 0xFFFFu), lang);
    if (!name && !val) return;
    const uint16_t *g = qs_cap_geo[pos - 1u];
    uint32_t acc = qs_accent[bank & 3u];
    stock_osd_rect(g, acc, acc, 0u);
    uint16_t r[4] = { (uint16_t)(g[0] + 2u), (uint16_t)(g[1] + 2u), (uint16_t)(g[2] - 4u), (uint16_t)(g[3] - 4u) };
    stock_osd_rect(r, 0x98u, 0x98u, 0u);
    if (pos == 1u) {
        static char buf[64];
        qs_fmt_pair(buf, sizeof buf, name, val);
        r[0] = 158u; r[1] = 360u; r[2] = 324u; r[3] = 28u;
        stock_text(lang, buf, -1, 24u, 5u, 0u, 1u, r, 0x22u, 0u);
        return;
    }
    r[0] = (uint16_t)(g[0] + 10u); r[1] = (uint16_t)(g[1] + 4u); r[2] = (uint16_t)(g[2] - 20u); r[3] = 28u;
    if (name) stock_text(lang, name, -1, 24u, 5u, 0u, 1u, r, 0x21u, 0u);
    r[1] = (uint16_t)(r[1] + 28u);
    if (val) stock_text(lang, val, -1, 24u, 5u, 0u, 1u, r, 0x21u, 0u);
}

void qs_draw_open(void) {
    qs_ui.restore_armed = 0u;
    qs_ui.detail = 0u;
    qs_ui.hidden = 0u;
    if (qs_ui.hud_active) {
        hud_qs_clear();
        qs_ui.hud_active = 0u;
    }
    uint32_t bank = qs_ui.bank & 3u;
    REG16(M_QS_STATE + 4u) = 0u;
    REG16(M_QS_STATE + 8u) = qs_ui.slot[bank];
    stock_qs_draw();
    if (qs_slot_menu_id(bank, qs_ui.slot[bank]) == MENU_CM_EFFECT) qs_draw_effect_slider(bank, qs_ui.slot[bank]);
    qs_draw_caption(bank, qs_ui.slot[bank]);
}
HOOK_CALL(M_QS_DRAW_OPEN_HOOK, qs_draw_open, M_QS_DRAW_EXPECT);

void qs_draw_hook(void) {
    uint32_t bank = qs_ui.bank & 3u;
    REG16(M_QS_STATE + 4u) = 0u;
    uint32_t slot = REG16(M_QS_STATE + 8u);
    qs_ui.slot[bank] = (uint8_t)slot;
    uint32_t id = qs_slot_menu_id(bank, slot);
    if (qs_ui.detail && qs_is_preview_item(id)) {
        uint8_t hkey = (uint8_t)(0x80u | (bank << 2) | (slot & 3u));
        if (qs_ui.hidden != hkey) {
            stock_osd_clear();
            qs_draw_dpad_bar(bank, slot);
            qs_ui.hidden = hkey;
        }
        stock_menu_refresh_flags();
        if (id == MENU_CM_EFFECT) {
            qs_draw_effect_slider(bank, slot);
        } else {
            stock_qs_draw_bottom();
            if (id < 0x0Au || id > 0x0Cu) qs_draw_slot_icon(bank, slot);
        }
        qs_draw_mini_cross(bank, slot);
        qs_draw_caption(bank, slot);
        if (qs_is_hud_item(id)) {
            hud_qs_preview();
            qs_ui.hud_active = 1u;
        } else if (qs_ui.hud_active) {
            hud_qs_clear();
            qs_ui.hud_active = 0u;
        }
        return;
    }
    if (qs_ui.hidden) {
        stock_osd_clear();
        qs_ui.hidden = 0u;
    }
    if (qs_ui.hud_active) {
        hud_qs_clear();
        qs_ui.hud_active = 0u;
    }
    stock_qs_draw();
    if (id == MENU_CM_EFFECT) qs_draw_effect_slider(bank, slot);
    qs_draw_caption(bank, slot);
}
HOOK_CALL(M_QS_DRAW_HOOK, qs_draw_hook, M_QS_DRAW_EXPECT);

// custom QS (Screen 0x44): extend bank selector from QS1..QS2 to QS1..QS4
const struct menu_row *cqs_page_table_hook(uint32_t id) {
    (void)id;
    uint32_t bank = REG8(M_CQS_STATE + 1u) & 3u;
    if (bank < 2u) return stock_get_menu_table((M_MENU_QS_SLOT0 - 2u) + bank);
    if (!cqs_ext_ready) {
        const struct menu_row *base = stock_get_menu_table(M_MENU_QS_SLOT0 - 2u);
        for (uint32_t b = 0; b < 2u; b++) {
            memcpy(cqs_ext_rows[b], base, sizeof cqs_ext_rows[b]);
            for (uint32_t s = 0; s < 4u; s++)
                cqs_ext_rows[b][s].id = MENU_QS3_SLOT0 + b * 4u + qs_slot_to_k[s];
        }
        cqs_ext_ready = 1u;
    }
    return cqs_ext_rows[bank - 2u];
}
HOOK_CALL(M_CQS_DRAW_TBL_HOOK, cqs_page_table_hook, M_MENU_GET_OLD);
HOOK_CALL(M_CQS_KEY_TBL_HOOK, cqs_page_table_hook, M_MENU_GET_OLD);

const struct icon *cqs_bank_icon_hook(uint32_t id) {
    (void)id;
    return qs_bank_icon(REG8(M_CQS_STATE + 1u));
}
HOOK_CALL(M_CQS_ICON_HOOK, cqs_bank_icon_hook, M_ICON_OLD);

void cqs_key_hook(uint32_t key) {
    if (REG8(M_CQS_STATE) == 0u && REG16(M_CQS_STATE + 4u) == 0u) {
        uint32_t bank = REG8(M_CQS_STATE + 1u) & 3u;
        if (key == 4u || key == 0x20u || key == 5u || key == 0x40u) {
            uint32_t step = (key == 4u || key == 0x20u) ? 3u : 1u;
            REG8(M_CQS_STATE + 1u) = (uint8_t)((bank + step) & 3u);
            REG16(M_CQS_STATE + 2u) = 1u;
            stock_cqs_draw();
            return;
        }
    }
    stock_cqs_key(key);
}
HOOK_CALL(M_CQS_KEY_HOOK, cqs_key_hook, M_CQS_KEY_EXPECT);

// picture settings (Screen 0x43): extend panel height 192 -> 248 and append Row 3 (Color Effect -5..+5)
HOOK_HALF(M_PIC_BG_RECT + 6u, 248u, 192u);

static __attribute__((noinline)) void pic_eff_sync(void) {
    uint8_t p = (uint8_t)cm_effect_to_pos(REG8(NV_CM_EFFECT));
    pic_eff.orig = p;
    pic_eff.cur = p;
    pic_eff.synced = 1u;
}

void pic_open_hook(void) {
    stock_pic_open();
    if (REG32(M_PIC_STATE + 4u) > 3u) REG32(M_PIC_STATE + 4u) = 0u;
    pic_eff_sync();
}
HOOK_CALL(M_PIC_BASE + 0x18Eu, pic_open_hook, M_PIC_BASE + 0x1A4u);

void pic_draw_hook(void) {
    if (!pic_eff.synced) pic_eff_sync();
    uint16_t box[4] = { 12u, 298u, 289u, 56u };
    if (REG32(M_PIC_STATE + 4u) == 3u)
        stock_osd_focus_box(box, 4u);
    else
        stock_osd_rect(box, 0x16u, 0x16u, 0u);
    uint16_t tr[4] = { 36u, 306u, 208u, 40u };
    uint32_t lang = stock_get_lang();
    stock_text(lang, stock_ui_string(SID_CM_EFFECT, lang), -1, 40u, 5u, 0u, 1u, tr, 0x21u, 0u);
    const struct icon *ic = stock_icon(0x9Bu);
    if (ic) {
        int32_t ix = 247 + ((32 - (int32_t)ic->w) >> 1);
        int32_t iy = 310 + ((32 - (int32_t)ic->h) >> 1);
        stock_osd_blit(ic->data, ix, iy, ic->w, ic->h, 0xC8u, 0xB9u, 1u, 1u);
    }
    draw_effect_slider(331, 340, pic_eff.cur, pic_eff.orig, 0x2Au, 536u, 307u);
    stock_osd_commit();
}
HOOK_CALL(M_PIC_BASE + 0x54u, pic_draw_hook, M_OSD_COMMIT_OLD);

void pic_key_hook(uint32_t key) {
    if (!pic_eff.synced) pic_eff_sync();
    uint32_t row = REG32(M_PIC_STATE + 4u);
    if (key == 2u) {
        REG32(M_PIC_STATE + 4u) = row ? row - 1u : 3u;
        stock_pic_draw();
        return;
    }
    if (key == 3u) {
        REG32(M_PIC_STATE + 4u) = row < 3u ? row + 1u : 0u;
        stock_pic_draw();
        return;
    }
    if (row == 3u && (key == 4u || key == 0x20u || key == 5u || key == 0x40u)) {
        uint32_t inc = (key == 5u || key == 0x40u);
        if (inc ? pic_eff.cur < 10u : pic_eff.cur > 0u) {
            pic_eff.cur = (uint8_t)(inc ? pic_eff.cur + 1u : pic_eff.cur - 1u);
            nv_set_cm_effect(pos_to_cm_effect(pic_eff.cur));
            stock_pic_draw();
        }
        return;
    }
    if (key == 1u) {
        if (pic_eff.cur != pic_eff.orig) {
            nv_set_cm_effect(pos_to_cm_effect(pic_eff.cur));
            pic_eff.orig = pic_eff.cur;
        }
    } else if (key == 6u || key == 9u || key == 0xAu || key == 0xCu) {
        if (pic_eff.cur != pic_eff.orig) {
            pic_eff.cur = pic_eff.orig;
            nv_set_cm_effect(pos_to_cm_effect(pic_eff.orig));
        }
    }
    stock_pic_key(key);
}
HOOK_CALL(M_PIC_BASE + 0x176u, pic_key_hook, M_PIC_BASE + 0x5Au);

// AEL "Custom" button remap (menu 0x23 value 3 -> Screen 0x28):
// SW28 task (ael_idle_poll) never touches OSD0/LINE_BUF; it posts (4,2) so UI task draws/clears on commit
static const uint16_t ael_toast_box[4] = { 128u, 44u, 384u, 32u };
static const uint16_t ael_toast_in[4]  = { 130u, 46u, 380u, 28u };
static const uint16_t ael_toast_txt[4] = { 136u, 46u, 368u, 28u };

static void ael_draw_toast(void) {
    stock_osd_rect(ael_toast_box, 0x27u, 0x27u, 0u);
    stock_osd_rect(ael_toast_in, 0x16u, 0x16u, 0u);
    stock_text(ael_st.toast_lang, ael_st.toast_buf, -1, 24u, 5u, 0u, 1u, ael_toast_txt, 0x22u, 0u);
}

static inline uint32_t ael_phys_held(void) {
    return ((REG32(M_KEY0) >> 16) & 3u) != 0u;
}

static const char *ael_item_name(uint32_t list_menu, uint32_t id, uint32_t lang) {
    const struct menu_row *t = menu_lookup(list_menu);
    if (!t) return 0;
    for (uint32_t i = 0u; t[i].id || t[i].flags || t[i].sid || t[i].get || t[i].set; i++)
        if (t[i].value == id) return stock_ui_string(t[i].sid >> 16, lang);
    return 0;
}

static void ael_step_menu(uint32_t list_menu, uint32_t menu_id, int32_t dir, uint32_t commit) {
    if (!menu_id) return;
    const struct menu_row *tbl = stock_get_menu_table(menu_id);
    if (!tbl) return;
    uint32_t cnt = stock_menu_count(tbl);
    if (cnt < 2u) return;
    int32_t cur = stock_menu_cur_idx(tbl);
    if (cur < 0 || (uint32_t)cur >= cnt) cur = 0;
    uint32_t next = (uint32_t)cur;
    for (uint32_t k = 0u; k < cnt; k++) {
        next = dir > 0 ? (next + 1u < cnt ? next + 1u : 0u)
                       : (next > 0u ? next - 1u : cnt - 1u);
        if ((tbl[next].flags & 0x01000000u) && tbl[next].set) break;
    }
    if (!tbl[next].set) return;
    tbl[next].set(tbl[next].value);
    stock_menu_refresh_flags();
    if (qs_is_hud_item(menu_id)) stock_screen_post(4u, 2u);

    uint32_t lang = stock_get_lang();
    const char *name = ael_item_name(list_menu, menu_id, lang);
    uint32_t vsid = tbl[next].sid >> 16;
    const char *val = vsid ? stock_ui_string(vsid, lang) : 0;
    if (qs_fmt_pair(ael_st.toast_buf, sizeof ael_st.toast_buf, name, val)) {
        ael_st.toast_lang = (uint8_t)lang;
        ael_st.toast_expire = 0u;
        ael_st.toast_on = 1u;
        ael_st.toast_ms = app_get_ms();
        if (commit) {
            ael_draw_toast();
            stock_osd_commit();
        }
    }
}

void ael_leave_lv(void) {
    ael_st.held = 0u;
    ael_st.dialed = 0u;
    ael_st.toast_on = 0u;
    ael_st.tap_pending = 0u;
    ael_st.toast_expire = 0u;
    dial_st.drawn = 0u;
    dial_st.pill_expire = 0u;
    lv_hud_stop();
}

// SW28 key-scan task only: never draw OSD0 or touch LINE_BUF here; post (4,2) for UI task
void ael_idle_poll(void) {
    uint32_t wake = 0u;
    if (ael_st.held && !ael_phys_held()) {
        uint32_t dialed = ael_st.dialed;
        ael_st.held = 0u;
        ael_st.dialed = 0u;
        if (!dialed && stock_ael_get() == 3u) {
            ael_st.tap_pending = 1u;
            wake = 1u;
        }
    }
    if (ael_st.toast_on && (uint32_t)(app_get_ms() - ael_st.toast_ms) >= 1400u) {
        ael_st.toast_on = 0u;
        ael_st.toast_expire = 1u;
        wake = 1u;
    }
    if (wake) stock_screen_post(4u, 2u);
}

void lv_key_hook(uint32_t key) {
    if (stock_ael_get() == 3u) {
        if (key == 0x08u) {
            uint32_t hold_id = ael_get_hold();
            if (!ael_phys_held()) {
                ael_st.held = 0u;
                ael_st.dialed = 0u;
                ael_step_menu(MENU_AEL_TAP, ael_get_tap(), 1, 1u);
            } else if (!ael_st.held) {
                ael_st.held = 1u;
                if (!hold_id) {
                    ael_st.dialed = 1u;
                    ael_step_menu(MENU_AEL_TAP, ael_get_tap(), 1, 1u);
                } else {
                    ael_st.dialed = 0u;
                }
            }
            return;
        }
        if ((key == 0x20u || key == 0x40u) && ael_phys_held()) {
            uint32_t hold_id = ael_get_hold();
            if (hold_id) {
                ael_st.held = 1u;
                ael_st.dialed = 1u;
                ael_step_menu(MENU_AEL_HOLD, hold_id, key == 0x40u ? 1 : -1, 1u);
                return;
            }
        }
    }
    if (key == 6u || key == 7u || key == 9u || key == 0xAu || key == 0xCu) {
        ael_st.toast_on = 0u;
        ael_st.toast_expire = 0u;
    }
    stock_lv_key(key);
}
HOOK_CALL(M_LV_KEY_SITE, lv_key_hook, M_LV_KEY_OLD);

void ael_lv_commit_hook(void) {
    if (ael_st.tap_pending) {
        ael_st.tap_pending = 0u;
        ael_step_menu(MENU_AEL_TAP, ael_get_tap(), 1, 0u);
    }
    if (ael_st.toast_on) {
        ael_draw_toast();
    } else if (ael_st.toast_expire) {
        ael_st.toast_expire = 0u;
        stock_osd_rect(ael_toast_box, 0u, 0u, 0u);
    }
    dial_draw_pill();
    stock_osd_commit();
    lv_hud_commit_done();
}
HOOK_CALL(M_LV_COMMIT1_SITE, ael_lv_commit_hook, M_LV_COMMIT_OLD);
HOOK_CALL(M_LV_COMMIT2_SITE, ael_lv_commit_hook, M_LV_COMMIT_OLD);
HOOK_CALL(M_LV_COMMIT3_SITE, ael_lv_commit_hook, M_LV_COMMIT_OLD);
HOOK_CALL(M_LV_COMMIT4_SITE, ael_lv_commit_hook, M_LV_COMMIT_OLD);

// LCD Brightness -5..+5 (0..10): keeps stock -3..+3 (35%..95%) intact, extends -5/-4 to 6%/20% & +4/+5 to 98%/100%
HOOK_HALF(M_LCD_BRI_BASE + 0x000u, 0x2024, 0x202E);
HOOK_HALF(M_LCD_BRI_BASE + 0x006u, 0x3089, 0x30B3);
HOOK_HALF(M_LCD_BRI_BASE + 0x00Cu, 0x2C05, 0x2C03);
HOOK_HALF(M_LCD_BRI_BASE + 0x0A8u, 0x2C0B, 0x2C07);
HOOK_HALF(M_LCD_BRI_BASE + 0x11Au, 0x290A, 0x2906);
HOOK_HALF(M_NV_DEFAULTS + 0xF4u,   0x0503, 0x0303);

__attribute__((minsize))
void lcd_bright_hook(uint32_t level) {
    static const uint8_t pwm[11] = {
        0x10u, 0x32u,
        0x59u, 0x73u, 0x8Cu, 0xA5u, 0xBFu, 0xD8u, 0xF2u,
        0xF9u, 0xFFu,
    };
    stock_lcd_pwm_set(pwm[level <= 10u ? level : 5u]);
}
HOOK_CALL(M_LCD_BRI1_SITE, lcd_bright_hook, M_LCD_BRI_OLD);
HOOK_CALL(M_LCD_BRI2_SITE, lcd_bright_hook, M_LCD_BRI_OLD);

// universal dial emulation (DISP + L/R chord, 400ms DISP sticky 1-hand mode, & Disable Dial/Encoder)
static const uint16_t dial_pill_box[4] = { 552u, 42u, 82u, 26u };

static inline uint32_t disp_phys_held(void) {
    return ((REG32(M_KEY0) >> 18) & 3u) != 0u;
}

static uint32_t dial_pill_present(void) {
    for (uint32_t y = 48u; y < 64u; y += 2u) {
        const uint8_t *row = OSD0_FB + y * 640u + 552u;
        for (uint32_t x = 0u; x < 82u; x++)
            if (row[x]) return 1u;
    }
    return 0u;
}

__attribute__((noinline, minsize))
static void dial_draw_pill(void) {
    if (dial_st.sticky) {
        if (dial_st.drawn && dial_pill_present()) return;
        stock_text(0u, "DIAL", -1, 24u, 6u, 1u, 1u, dial_pill_box, 0x4024u, 0u);
        dial_st.drawn = 1u;
    } else if (dial_st.pill_expire) {
        dial_st.pill_expire = 0u;
        dial_st.drawn = 0u;
        stock_osd_rect(dial_pill_box, 0u, 0u, 0u);
    }
}

static void dial_wake_ui(void) {
    uint32_t scr = stock_ui_screen_id();
    if (scr == SCREEN_LV || scr == SCREEN_QS) stock_screen_post(4u, 2u);
}

__attribute__((minsize))
void dial_emu_poll(void) {
    if (!dial_st.held && !dial_st.sticky) return;
    if (dial_st.held) {
        if (!disp_phys_held()) {
            uint32_t used = dial_st.used;
            dial_st.held = 0u;
            dial_st.used = 0u;
            if (!used) stock_screen_post(5u, 0x07u);
        } else if (!dial_st.used && (uint32_t)(app_get_ms() - dial_st.press_ms) >= 400u) {
            if (stock_ui_screen_id() != SCREEN_LV || stock_lv_disp_get() != 3u) {
                dial_st.sticky = 1u;
                dial_st.used = 1u;
                dial_st.pill_expire = 0u;
                dial_wake_ui();
            }
        }
    }
    if (dial_st.sticky && (REG8(DP2M_RLS_STATE) | REG8(DP2M_RLS_STATE + 1u)) != 0u) {
        dial_st.sticky = 0u;
        dial_st.pill_expire = 1u;
        dial_wake_ui();
    }
}

__attribute__((minsize))
void key_post_hook(uint32_t ev, uint32_t key) {
    if (key == 0x20u || key == 0x40u) {
        if (iq_get_mute_dial()) return;
    } else if (key == 0x07u) {
        if (dial_st.held) return;
        if (dial_st.sticky) {
            dial_st.sticky = 0u;
            dial_st.pill_expire = 1u;
            if (disp_phys_held()) {
                dial_st.held = 1u;
                dial_st.used = 1u;
            }
            dial_wake_ui();
            return;
        }
        if (disp_phys_held()) {
            dial_st.held = 1u;
            dial_st.used = 0u;
            dial_st.press_ms = app_get_ms();
            return;
        }
    } else if (key == 0x04u || key == 0x05u) {
        if (disp_phys_held()) {
            dial_st.held = 1u;
            dial_st.used = 1u;
            key = key == 0x04u ? 0x20u : 0x40u;
        } else if (dial_st.sticky) {
            key = key == 0x04u ? 0x20u : 0x40u;
        }
    } else if (dial_st.sticky && (key == 0x06u || key == 0x0Au || key == 0x0Cu)) {
        dial_st.sticky = 0u;
        dial_st.pill_expire = 1u;
    }
    stock_screen_post(ev, key);
}
HOOK_CALL(M_KEY_POST_SITE, key_post_hook, M_SCREEN_POST_OLD);
