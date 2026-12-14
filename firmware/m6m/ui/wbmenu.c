// Custom WB screen 0x2C, opened from the WB list's Custom row
#include "dp2m.h"
#include "catalog.h"

#define WB_ROWS 5u

static struct { uint8_t full, sel, prev; } wb_scr;

uint32_t wb_screen_open(void) {
    stock_screen_post(1u, SCREEN_WB);
    return 0u;
}
HOOK_WORD(M_WB_CUSTOM_EXTRA, wb_screen_open, M_WB_CUSTOM_EXTRA_OLD);
// the menu refresh copies this const back into the row
HOOK_WORD(M_WB_CUSTOM_FN, wb_screen_open, M_WB_CUSTOM_EXTRA_OLD);

// rows: Measure White, White Point, Color Temp., G/M, A/B (wb[row - 2])
static const char *wb_val(uint32_t row, uint32_t lang, char *b) {
    const int8_t *w = wb_cfg();
    if (row == 0u) return ">";
    if (row == 1u) return stock_ui_string(SID_WB_SRC0 + (w[WB_SRC] ? 1u : 0u), lang);
    int32_t v = w[row - 2u];
    if (row == 2u) {
        uint32_t n = (uint32_t)(v + WB_K0);
        b[0] = (char)('0' + n / 10u);
        b[1] = (char)('0' + n % 10u);
        b[2] = b[3] = '0';
        b[4] = 'K';
        b[5] = 0;
    } else if (!v) {
        b[0] = '0';
        b[1] = 0;
    } else {
        b[0] = "GMAB"[(row - 3u) * 2u + (v > 0)];
        b[1] = (char)('0' + (v < 0 ? -v : v));
        b[2] = 0;
    }
    return b;
}

static void wb_draw(uint32_t all) {
    uint32_t lang = stock_get_lang();
    if (wb_scr.full) {
        li_frame(lang, SID_WB_TITLE, 6u);
        wb_scr.full = 0u;
        all = 1u;
    }
    for (uint32_t i = 0u; i < WB_ROWS; i++) {
        if (!all && i != wb_scr.sel && i != wb_scr.prev) continue;
        char b[8];
        stock_draw_menu_row(i, i == wb_scr.sel, 1u, 1u, stock_ui_string(SID_WB_ROW0 + i, lang), wb_val(i, lang, b), 0u, 4u, 0u);
    }
    wb_scr.prev = wb_scr.sel;
    stock_osd_commit();
}

static void wb_step(uint32_t row, int32_t d) {
    int8_t *w = wb_cfg();
    if (row == 1u) {
        w[WB_SRC] = !w[WB_SRC];
    } else {
        uint32_t i = row - 2u;
        int32_t v = w[i] + d;
        if (i ? v < -9 || v > 9 : v < WB_K_MIN || v > WB_K_MAX) return;
        w[i] = (int8_t)v;
        if (i == WB_K) w[WB_SRC] = 1;
    }
    wb_sync();
}

// half-press unwinds to LV here w/o telling non-stock screens
void wb_scr_switch(uint32_t id, uint32_t arg) {
    const uint8_t *st = (const uint8_t *)M_SCR_STACK;
    uint32_t i = 0u;
    while (i < 8u && st[i] && st[i] != id) i++;
    while (++i < 8u)
        if (st[i] == SCREEN_WB) wb_push();
    stock_scr_switch(id, arg);
}
HOOK_CALL(M_SCR_SWITCH_SITE, wb_scr_switch, M_SCR_SWITCH_OLD);

uint32_t wb_screen(uint32_t msg, uint32_t arg) {
    if (msg == 5u) {
        uint32_t row = wb_scr.sel;
        if (arg == 2u || arg == 3u) {
            wb_scr.sel = (uint8_t)((row + (arg == 2u ? WB_ROWS - 1u : 1u)) % WB_ROWS);
            wb_draw(0u);
        } else if (row && (arg == 4u || arg == 5u || arg == 0x20u || arg == 0x40u)) {
            wb_step(row, arg == 5u || arg == 0x40u ? 1 : -1);
            wb_draw(1u);
        } else {
            wb_push();
            if (row == 0u && (arg == 1u || arg == 5u)) stock_screen_post(1u, SCREEN_WB_MEASURE);
            else if (arg == 1u) stock_screen_post(3u, 0u);
            else sub_nav_exit(arg);
        }
    } else if (msg == 4u && arg <= 3u) {
        if (arg <= 1u) wb_scr.sel = wb_scr.prev = wb_cfg()[WB_SRC] ? 2u : 0u;
        wb_scr.full = 1u;
        wb_draw(1u);
    }
    return 0u;
}
