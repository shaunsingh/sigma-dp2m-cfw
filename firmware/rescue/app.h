/* SPDX-License-Identifier: GPL-2.0-or-later */
/* applet header, screen & keys, for one applet per binary. wants a `g` w/ api & prev */
#ifndef RESCUE_APP_H
#define RESCUE_APP_H

#include <stdint.h>

#include "applet.h"
#include "font5x7.h"

int32_t dp2m_rescue_entry(const struct dp2m_app_api *api, uint32_t cmd, uint32_t arg);

__attribute__((section(".dp2m.hdr"), used)) const struct dp2m_app_hdr g_hdr;
extern uint8_t __image_end[], __bss_end[];
const struct dp2m_app_hdr g_hdr = {
    .magic = DP2M_APP_MAGIC,
    .abi_ver = DP2M_APP_ABI_VER,
    .load_va = DP2M_APP_LOAD_VA,
    .entry_va = (uint32_t)&dp2m_rescue_entry,
    .image_size = (uint32_t)__image_end - DP2M_APP_LOAD_VA,
    .bss_end = (uint32_t)__bss_end,
};

__attribute__((used)) void *memset(void *d, int c, size_t n) {
    uint8_t *p = d;
    while (n--) *p++ = (uint8_t)c;
    return d;
}

#define APP_FN __attribute__((unused)) static

/* screen: RGBA4444, 5x7 font x2 */
#define C_BG   0x111Fu
#define C_TXT  0xDDEFu
#define C_DIM  0x888Fu
#define C_OK   0x4B6Fu
#define C_WARN 0xEB2Fu
#define C_ERR  0xE59Fu

APP_FN void rect(uint32_t x, uint32_t y, uint32_t w, uint32_t h, uint16_t col) {
    for (uint32_t r = y; r < y + h; r++) {
        uint16_t *p = g.api->argb_fb + r * 640u + x;
        for (uint32_t i = 0u; i < w; i++) p[i] = col;
    }
}

APP_FN uint32_t text(uint32_t x, uint32_t y, const char *s, uint16_t col) {
    for (; *s && x + 10u <= 640u; s++, x += 12u) {
        const uint8_t *gl = font5x7[(uint8_t)*s - 0x20u];
        for (uint32_t c = 0u; c < 5u; c++)
            for (uint32_t r = 0u; r < 7u; r++)
                if ((gl[c] >> r) & 1u) rect(x + 2u * c, y + 2u * r, 2u, 2u, col);
    }
    return x;
}

APP_FN uint32_t hex(uint32_t x, uint32_t y, uint32_t v, uint32_t digits, uint16_t col) {
    char s[9];
    for (uint32_t i = 0u; i < digits; i++) s[i] = "0123456789ABCDEF"[(v >> (4u * (digits - 1u - i))) & 15u];
    s[digits] = 0;
    return text(x, y, s, col);
}

APP_FN uint32_t dec(uint32_t x, uint32_t y, uint32_t v, uint16_t col) {
    static const uint32_t p10[10] = { 1000000000u, 100000000u, 10000000u, 1000000u, 100000u, 10000u, 1000u, 100u, 10u, 1u };
    char s[11];
    uint32_t n = 0u;
    for (uint32_t i = 0u; i < 10u; i++) {
        char d = '0';
        while (v >= p10[i]) { v -= p10[i]; d++; }
        if (d != '0' || n || i == 9u) s[n++] = d;
    }
    s[n] = 0;
    return text(x, y, s, col);
}

/* newly pressed keys; keys held since before a page opened don't count */
APP_FN uint32_t keys(void) {
    struct dp2m_input_snapshot in;
    g.api->poll_input(&in);
    uint32_t fresh = in.held_mask & ~g.prev;
    g.prev = in.held_mask;
    return fresh;
}

#endif
