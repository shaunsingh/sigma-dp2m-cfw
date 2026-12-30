// update stage 2 fixes for sigma's bridge M6M; runs from its dead Ram_Check code
#include <stdint.h>

extern uint32_t stock_sio_busy(uint32_t ch);
extern void stock_dly_tsk(uint32_t ms);
extern uint32_t stock_m5_busy(void);
extern uint32_t stock_m5_launch(void);
extern uint32_t stock_bat_mv(uint16_t *mv);
extern uint32_t stock_bat_soc(uint8_t *pct);
extern void stock_pwr_hold(uint32_t mask);
extern void stock_pwr_release(uint32_t mask);
extern uint32_t stock_upd_scan(char *path);
extern uint32_t stock_upd_pkg(uint32_t kind, const char *path);
extern uint32_t stock_upd_run(void);
extern void stock_err_screen(uint32_t code);
extern uint32_t stock_ui_lang(void);
extern const char *stock_ui_string(uint32_t sid, uint32_t lang);
extern void stock_draw_text(const char *s, const int16_t *rect, uint32_t size, uint32_t align,
                            uint32_t bg, uint32_t color, uint32_t on);
extern void stock_osd_show(void);

extern volatile uint32_t m5_erasing;   // spare word of the Ram_Check state
extern const uint16_t stock_boot_mv;   // reading that passed the 3.2 V boot gate

#define SID_BATTERY_EMPTY 0x25Du
#define SID_NO_FILE 0x262u

// stock: 1..3 from the package path; ours:
#define ERR_M5 2u        // M5 refused the upload, nothing erased
#define ERR_NO_PKG 4u    // stock says "complete"
#define ERR_BATTERY 5u   // checked before the M5 is touched
#define ERR_M5_TIMEOUT 6u // M5 took the erase command & never reported back

#define PWR_UPD 0x300u

// stock waits forever here once the M5 NOR is bad. callers retry 6x, then give up
void m5_wait_idle(void) {
    for (uint32_t n = 10000u; n && (stock_sio_busy(0u) || stock_m5_busy()); n--) stock_dly_tsk(1u);
}

uint32_t m5_launch(void) {
    m5_erasing = 1u;
    return stock_m5_launch();
}

static uint32_t battery_ok(void) {
    uint16_t mv;
    uint8_t soc;
    if (stock_bat_mv(&mv)) mv = stock_boot_mv;
    if (stock_bat_soc(&soc)) soc = 0u;
    return mv >= 3650u || (mv >= 3400u && soc >= 50u);
}

// stock only takes a scan result of exactly 8 / 4 / 1 & reports everything else as done
uint32_t upd_stage2(void) {
    char path[20]; // scan fills it whenever bit 3 is set
    uint32_t rc;
    m5_erasing = 0u;
    stock_pwr_hold(PWR_UPD);
    const uint32_t kind = stock_upd_scan(path);
    if (!(kind & 8u) && kind != 4u && kind != 1u) {
        rc = ERR_NO_PKG;
    } else if (!battery_ok()) {
        rc = ERR_BATTERY;
    } else {
        rc = kind & 8u ? stock_upd_pkg(8u, path) : stock_upd_run();
        if (rc == ERR_M5 && m5_erasing) rc = ERR_M5_TIMEOUT;
    }
    // keep power save off on errors, the M5 may still be at it
    if (!rc) stock_pwr_release(PWR_UPD);
    return rc;
}

void upd_error(uint32_t code) {
    static const int16_t rect[4] = {40, 363, 560, 96};
    const char *s = "Don't remove the battery yet!\xC2\xA0Wait 10 minutes first.";
    stock_err_screen(code);
    if (code < ERR_NO_PKG) return;
    if (code != ERR_M5_TIMEOUT)
        s = stock_ui_string(code == ERR_BATTERY ? SID_BATTERY_EMPTY : SID_NO_FILE, stock_ui_lang());
    stock_draw_text(s, rect, 0x28u, 5u, 0u, 0x22u, 1u);
    stock_osd_show();
}
