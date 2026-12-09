// SD .cube import (Setup P4 > Other Settings > Import .cube LUT, screen 0x2A): lists .cube files in
// the card root, picks a LUT1.BIN..LUT8.BIN slot, compiles on camera (lutfit.c) & writes I:\LUTn.BIN
#include "dp2m.h"
#include "catalog.h"
#include "lutfit.h"

#define LI_MAX   48u
#define LI_NAME  96u
#define LI_CHUNK 0x8000u
#define LI_PSAVE 0x40000000u /* same power-save inhibit bit as DOOM; never active together */

enum { LI_LIST, LI_PICK, LI_MSG };

static struct {
    uint16_t n, sel, prev, top, full, mode, pick, msg;
    char name[LI_MAX][LI_NAME];
} li;
static uint32_t li_dirent[0x230u / 4u];

static uint32_t li_len(const char *s) {
    uint32_t n = 0u;
    while (s[n]) n++;
    return n;
}

static char *li_cat(char *d, const char *s) {
    while ((*d = *s++)) d++;
    return d;
}

static const struct menu_row *li_slots(void) {
    return stock_get_menu_table(MENU_PAPER_CLS0 + 3u) + 1; /* LUT1.BIN..LUT8.BIN without Auto */
}

/* .cube files in the card root; the 8.3 alias stands in when the long name is missing (characters outside CP932) or too long */
static void li_scan(void) {
    uint32_t h = 0u;
    li.n = 0u;
    if (stock_mdf_opendir("I:\\", &h) != 0) return;
    while (li.n < LI_MAX && stock_mdf_readdir(h, li_dirent) == 0) {
        const char *nm = (const char *)li_dirent;
        uint32_t n = li_len(nm), j = 0u;
        if (!n || n >= LI_NAME) n = li_len(nm += 0x200);
        if (n && (nm[n - 1u] | 0x20) == 'e') n--;
        if ((((const uint8_t *)li_dirent)[0x20D] & 0x10u) || n < 5u || nm[0] == '.') continue;
        while (j < 4u && (nm[n - 4u + j] | 0x20) == ".cub"[j]) j++;
        if (j == 4u) li_cat(li.name[li.n++], nm);
    }
    stock_mdf_closedir(h);
}

void li_text(uint32_t lang, const char *s, uint32_t y) {
    uint16_t r[4] = { 20u, (uint16_t)y, 600u, 32u };
    stock_text(lang, s, -1, 24u, 5u, 0u, 1u, r, 0x22u, 0u);
}

/* background, title & bottom guide bar: 6 = "OK  MENU Cancel" (list, picker), 0 = empty bar */
void li_frame(uint32_t lang, uint32_t title, uint32_t guide) {
    stock_osd_clear_bg(0x98u);
    stock_draw_title_bar(stock_ui_string(title, lang), 0x24u, 0x25u);
    stock_qs_draw_bar_bg(guide, 0u);
}

/* stock "(OK) OK" (sid 0xEE) where the guide bar puts it (all models), over an empty guide bar */
void li_ok_guide(uint32_t lang) {
    uint16_t r[4] = { 28u, 434u, 584u, 40u };
    stock_text(lang, stock_ui_string(0xEEu, lang), -1, 0x28u, 5u, 0u, 1u, r, 0x21u, 0u);
}

static void li_draw(void) {
    uint32_t lang = stock_get_lang();
    uint32_t msg = li.mode == LI_MSG || !li.n;
    uint32_t full = li.full || msg;
    uint32_t top = li.top;
    if (li.sel < top) top = li.sel;
    else if (li.sel >= top + 6u) top = li.sel - 5u;
    if (top != li.top) full = 1u;
    li.top = (uint16_t)top;
    if (full) {
        li_frame(lang, SID_LUT_IMPORT, msg ? 0u : 6u);
        li.full = 0u;
    }
    if (msg) {
        char buf[LI_NAME + 16u];
        char *p = li_cat(buf, stock_ui_string(li.n ? SID_LI_MSG0 + li.msg : SID_LI_NONE, lang));
        if (li.n && li.msg == 0u) li_cat(li_cat(p, " "), stock_ui_string(li_slots()[li.pick].sid >> 16, lang));
        li_text(lang, buf, 200u);
        if (li.n) li_text(lang, li.name[li.sel], 240u);
        li_ok_guide(lang); /* any key dismisses */
    } else {
        for (uint32_t slot = 0u, i = top; slot < 6u && i < li.n; slot++, i++)
            if (full || i == li.sel || i == li.prev)
                stock_draw_menu_row(slot, i == li.sel, 1u, 1u, li.name[i], "", 0u, 4u, li.mode == LI_PICK && i == li.sel);
        li.prev = li.sel;
        if (li.mode == LI_PICK) stock_draw_picker(li_slots(), li.sel - top, li.pick, 4u);
    }
    stock_osd_commit();
}

/* 0 ok, 1 not a 3D .cube, 2 > 65^3, 3 no memory, 4 read error, 5 write error */
#define LI_WS_ALIGNED ((LF_WS_BYTES + 31u) & ~31u)
static uint32_t li_convert(const char *name, uint32_t slot) {
    uint8_t *raw = stock_malloc(LI_WS_ALIGNED + 32u + LI_CHUNK + LF_D2ML_LEN);
    if (!raw) return 3u;
    struct lf_ws *w = (struct lf_ws *)(((uintptr_t)raw + 31u) & ~(uintptr_t)31u);
    char *buf = (char *)w + LI_WS_ALIGNED;
    uint8_t *blob = (uint8_t *)buf + LI_CHUNK;
    char path[LI_NAME + 4u];
    li_cat(li_cat(path, "I:\\"), name);
    uint32_t rc = 4u;
    int32_t fd = stock_mdf_open(path, 0u, 0u);
    if (fd >= 0) {
        lf_init(w);
        w->tick = stock_dly_tsk; /* the fit runs ~1 s on the UI task: let other tasks in once per step */
        for (;;) {
            uint32_t got = 0u;
            hw_dcache_sync();
            int32_t e = stock_mdf_read(fd, buf, LI_CHUNK, &got);
            hw_dcache_sync();
            if (e == -501 || (e == 0 && !got)) {
                rc = lf_finish(w);
                break;
            }
            if (e != 0 || got > LI_CHUNK) break;
            lf_feed(w, buf, got);
            if (w->err) {
                rc = w->err;
                break;
            }
        }
        stock_mdf_close(fd);
    }
    if (!rc) {
        if (!w->tag_set) {
            /* tag = file stem like lut.rs, ASCII only (Shift-JIS double-byte pairs dropped) */
            const uint8_t *s = (const uint8_t *)name, *end = s;
            for (const uint8_t *p = s; *p; p++)
                if (*p == '.') end = p;
            for (uint32_t k = 0u; s < end && k < 7u; s++) {
                if (*s >= 0x80u) s += *s < 0xA0u || *s >= 0xE0u;
                else if ((uint8_t)(*s - 0x20u) < 0x5Fu) w->tag[k++] = (char)*s;
            }
        }
        static const uint32_t meta = DP2M_SDLUT_META;
        lf_fit(w, blob, (const uint8_t *)&meta);
        memcpy(path + 3, "LUT1.BIN", 9u);
        path[6] = (char)('1' + slot);
        rc = 5u;
        fd = stock_mdf_create(path, 0u);
        if (fd >= 0) {
            uint32_t got = 0u;
            hw_dcache_clean_range(blob, LF_D2ML_LEN);
            if (stock_mdf_write(fd, blob, LF_D2ML_LEN, &got) == 0 && got == LF_D2ML_LEN) rc = 0u;
            if (stock_mdf_close(fd) != 0) rc = 5u;
        }
    }
    stock_free(raw);
    return rc;
}

static void li_key(uint32_t ev) {
    if (li.mode == LI_MSG && ev <= 6u) {
        li.mode = LI_LIST;
        li.full = 1u;
    } else if (!li.n) {
        sub_nav_exit(ev <= 6u ? 6u : ev); /* "no .cube files": OK / D-pad / MENU go back */
        return;
    } else if (ev == 1u || ev == 5u) {
        if (li.mode == LI_LIST) {
            uint32_t cur = REG8(NV_LUT_SLOT);
            li.pick = (uint16_t)(cur - 1u < 8u ? cur - 1u : 0u);
            li.mode = LI_PICK;
        } else {
            uint32_t lang = stock_get_lang();
            li.mode = LI_MSG;
            li_frame(lang, SID_LUT_IMPORT, 0u);
            li_text(lang, stock_ui_string(SID_LI_BUSY, lang), 200u);
            li_text(lang, li.name[li.sel], 240u);
            stock_osd_commit();
            stock_psave_inhibit(LI_PSAVE);
            li.msg = (uint16_t)li_convert(li.name[li.sel], li.pick);
            stock_psave_release(LI_PSAVE);
        }
    } else if (ev == 2u || ev == 3u) {
        uint16_t *v = li.mode == LI_PICK ? &li.pick : &li.sel;
        uint32_t n = li.mode == LI_PICK ? 8u : li.n;
        *v = (uint16_t)(ev == 2u ? (*v ? *v - 1u : n - 1u) : (*v + 1u < n ? *v + 1u : 0u));
    } else if (ev == 4u || ev == 6u) {
        if (li.mode == LI_LIST) {
            if (ev == 6u) sub_nav_exit(ev);
            return;
        }
        li.mode = LI_LIST;
        li.full = 1u;
    } else {
        sub_nav_exit(ev);
        return;
    }
    li_draw();
}

uint32_t lutimp_open(void) {
    volatile uint32_t keep = (uint32_t)(uintptr_t)lutimp_screen;
    (void)keep;
    stock_screen_post(1u, SCREEN_LUT_IMPORT);
    return 0u;
}

uint32_t lutimp_screen(uint32_t msg, uint32_t arg) {
    if (msg == 5u) {
        li_key(arg);
    } else if (msg == 4u && arg <= 3u) {
        if (arg <= 1u) {
            li_scan();
            li.sel = li.prev = li.top = 0u;
            li.mode = LI_LIST;
        }
        li.full = 1u;
        li_draw();
    }
    return 0u;
}
