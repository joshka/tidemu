/* SPDX-License-Identifier: MIT OR Apache-2.0 */
/* Synthetic TD-H3 image for tidemu only (never flashed): the positive case for the scenario lines uart0,
 * expect-uart0-hex and ble-link (scenarios/synthetic/ble-echo.scn). UART0 at 9615 Bd as hal_td_h3.c's
 * uart0_init; each byte received is echoed, +1 while the BLE link input P4.0 (hal_ble_link) is high. */
#include <stdint.h>

__sfr __at(0x98) SCON;
__sfr __at(0x99) SBUF;
__sfr __at(0xC0) P4;
__sbit __at(0x98) RI;
__sbit __at(0x99) TI;
#define BRT1D_L (*(volatile __xdata uint8_t *)0xF5C5)
#define BRT1D_H (*(volatile __xdata uint8_t *)0xF5C6)

void main(void)
{
    uint8_t b;
    BRT1D_L = 0xC8;
    BRT1D_H = 0xFE;
    SCON = 0x50;
    for (;;) {
        if (!RI)
            continue;
        RI = 0;
        b = SBUF;
        if (P4 & 0x01)
            b++;
        TI = 0;
        SBUF = b;
        while (!TI)
            ;
    }
}
