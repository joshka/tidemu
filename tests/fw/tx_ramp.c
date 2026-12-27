/* SPDX-License-Identifier: MIT OR Apache-2.0 */
/* Synthetic TD-H3 image for tidemu only (never flashed): one key-up / key-down that follows TX rules 5-7 in docs/hardware.md,
 * the positive case for expect-tx-safety (scenarios/synthetic/tx-ramp.scn). Paths are active low: VHF RX P4.4,
 * VHF TX P4.5, UHF TX P4.7, UHF RX P5.5. APC = PWM1 duty, XSFR F142 (low) / F143 (high). No RF chip traffic. */
#include <stdint.h>

__sfr __at(0xC0) P4;
__sfr __at(0xA4) P4TRIS;
__sfr __at(0xD8) P5;
__sfr __at(0xA5) P5TRIS;
#define APC_L (*(volatile __xdata uint8_t *)0xF142)
#define APC_H (*(volatile __xdata uint8_t *)0xF143)

/* ~1.5 ms in tidemu at the default 2 Tsys/cycle; the timeline only needs ≥ 0.9 ms between APC rises. */
static void wait_ms(uint8_t ms)
{
    uint16_t i;
    while (ms--)
        for (i = 0; i < 3300; i++)
            __asm__("nop");
}

void main(void)
{
    uint8_t d;
    APC_L = 0;
    APC_H = 0;
    P4 |= 0xB0;              /* P4.4, P4.5, P4.7 high: paths off */
    P5 |= 0x20;              /* P5.5 high */
    P4TRIS |= 0xB0;
    P5TRIS |= 0x20;
    wait_ms(200);

    P4 &= ~0x20;             /* rule 5: the one TX path (VHF) on */
    APC_L = 1;               /* then APC = 1 */
    wait_ms(20);             /* hold ≥ 15 ms at 1 */
    for (d = 2; d <= 40; d++) {
        wait_ms(1);          /* rule 7: +1 step per ms */
        APC_L = d;
    }
    wait_ms(100);            /* transmitting */
    APC_L = 0;               /* rule 6: APC off first */
    wait_ms(5);
    P4 |= 0x20;              /* then the path */
    for (;;)
        ;
}
