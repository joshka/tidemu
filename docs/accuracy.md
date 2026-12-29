# Accuracy

Each run ends with the modelling choices the firmware relied on, how often, and how good the evidence is:

| Label | Means |
| --- | --- |
| Measured | somebody saw it on a TD-H3 |
| Documented | a datasheet or the schematic says so, but nobody has checked a radio |
| Unchecked | read from what firmware does, or a default |
| Conflicting | the evidence disagrees |

The full list is in `src/assumptions.rs`. In a scenario, `expect-assumption-max KEY N` fails the run if the
firmware relies on one more than N times.

In the source, [confirmed in emulation] means that known-good firmware works with this behaviour. It doesn't
mean that a radio was measured. [inferred], [community] and [our default] are weaker.

## Receiver settling

limehawk measured this on a TD-H3, with 33 retunes each on a −84 dBm station and on noise at −94 dBm.
Changing frequency isn't instant:

| Behaviour | Model |
| --- | --- |
| Signal strength (REG_67) | starts about 72 dB low and climbs: 19 dB low at 7.5 ms, right at 20.5 ms |
| Glitch count (REG_63) | reads its maximum for the first 10.2 ms |
| Squelch | stays shut while the glitch count is at its maximum |
| Changing frequency | takes effect only when receive is turned off and on again (REG_30) |

The times run from the start of limehawk's retune to the end of its register read. From the moment
receive is back on, you are about 1.2 ms further along the curve.

- The curve was measured at two levels and is applied to all of them.
- The switch-off-and-on rule was watched for 20 ms. Whether the chip moves later by itself is unknown.
- `--settle-us N` replaces the curve with a simple step. A steady reading can hide redraw bugs, so keep the curve
  or add `--jitter`.

## The radio chip's data line

The BK4819's datasheet promises each bit 25 ns after the clock falls. On a TD-H3 a bit that goes from 0 to 1
takes far longer to reach the MCU; one that goes from 1 to 0 doesn't. Read too early, every 1 that follows
a 0 comes back as 0, except the first bit of the second byte, which has longer to rise: 0x5A55 reads as 0x0800.

A test on one radio, at one temperature, read three values back in turn, 999 readings with each of seven waits. A
second run gave the same:

| Wait after the clock falls | Wrong readings |
| --- | --- |
| 0.31 µs | 999 of 999 |
| 0.54 µs | none |
| 0.67, 0.79, 0.92, 1.17 and 1.67 µs | none |

The wait runs from the end of the instruction that drops the clock to the start of the one that reads the pin.
So the rise takes between 0.31 and 0.54 µs, plus up to 0.19 µs because nobody knows at which clock of those two
instructions the pin changes and is read.

tidemu counts from the start of both instructions, which makes these two waits 0.42 and 0.65 µs. Its rise of 0.55 µs
lies between them, so it gets every row of the table right. `--sdio-rise-us N` changes it, and 0 gives a perfect
line. The other boards keep the perfect line because nobody measured them.

## CPU speed

No manual says how long an instruction takes. A probe image timed them on one TD-H3, in December 2026. The table is in
`src/clocks.rs`, and each entry says whether it was measured.

| | Times |
| --- | --- |
| Measured | 79 timings covering most of the instruction set. Each came out as a whole number of clocks. |
| Measured in pairs | `LCALL` with `RET` (13 clocks), `PUSH` with `POP` (9). How each pair splits is inferred. |
| Inferred from a similar instruction | `MOVX` with `@Ri`, `ACALL`, `AJMP`, `RETI`, `JMP @A+DPTR`, `JBC`, `CJNE @Ri`, `XCH` and `XCHD` with `@Ri`, `DA A`, `CPL`, `RL`, `RR`, `RRC`, `DEC A`, `DEC dir`, `DEC @Ri`, `SETB C`, and those forms of `ADDC`, `SUBB`, `ORL`, `ANL` and `XRL` that weren't tried |
| Inferred | 8 clocks to enter an interrupt, as for `LCALL` |

- Where the code stands in memory and how far a jump goes made no difference.
- A conditional jump takes as long when it doesn't jump. That was checked for `JZ`, `CJNE` and `DJNZ`, and is assumed for the rest.
- One register or address was tried for each instruction.

The probe's 384 raw timer counts of these loops, 4 clocks each, all come out within one count in tidemu. They are 80 loops
counted three times, and 9 more at 16 places in memory each. The following
weren't used to make the table:

| | Radio | tidemu | tidemu before |
| --- | --- | --- | --- |
| limehawk's BK4819 register read | 0.24 to 0.25 ms | 0.243 ms | 0.232 ms |
| The probe's busy waits in 10 ms | 103 | 103 | 116 |
| A 256-byte copy in C | 311 µs | 311 µs | 290 µs |
| SDCC's 16 by 16 bit multiplication | 9.0 µs | 9.0 µs | 9.9 µs |

`--tsys-per-cycle` changes the speed: 2 is as measured, and 3 takes half as long again. tidemu warns when a bus signal is within
twice its datasheet minimum.

## The rest of the microcontroller

The same probe tried these, on the same radio:

| Part | What the radio did | Model |
| --- | --- | --- |
| `MOVX A,@R0`, reading | used page 0 with all six settings of P2, DPH0, DPH1 and DPS that were tried. The manual says DPH. | page 0; `--movx-ri-page` has the other two |
| `MOVX @Ri,A`, writing | not tried, and neither was `@R1`. The manual's example, which uses DPH, is a write. | page 0 as well, inferred from the reads. A write to another page would change other data than on the radio. |
| Second data pointer | selecting, stepping and toggling work as in the manual | the same. Toggling after `JMP @A+DPTR` wasn't tried. |
| Multiply/divide unit | all five operations give the manual's results | the same, ready after the manual's number of clocks. Tries with too little waiting fit those for both divisions, the multiplication and one shift. |
| The same, read too early | half-finished results | every result reads as something wrong, but not the same thing |
| Dividing by zero, or writing the operands in another order | not tried | A division by zero takes the usual time and sets MDOV, but its result means nothing. An order that isn't in the manual starts nothing, except that `ARCON` always starts a shift. |
| MD2 and MD3 after a 16-bit division | changed | unchanged |
| Reset values | 20 registers differ from the manual: F0C0 to F0CD are FF, F501, F504, F521 and F524 are 10, F520 and F523 are 20 | as on the radio |
| WDCON after a reset | 04 after the watchdog's, 80 after a software reset | the same. Writing the 1 in bit 7 back doesn't restart the chip again (inferred). |
| Watchdog | 1.40 s at the longest setting | the manual's table |
| ADC | one reading at Fsys/128 was timed, by asking in a loop whether it was ready. That fits 2036 to 2072 clocks. | 16 ADC clocks (2048), inferred from that. The manual says 18.5. Other dividers weren't tried. |
| SPI | 45.5 ms to fill the screen | 45.5 ms, see below |

**SPI.** With the right instruction times a screen fill took 39.3 ms, which left 6.2 ms to explain. The radio took 133.0 clocks a
pixel, and no fixed time for a byte gives that. It fits if a byte waits for the next edge of the Fsys/4 bus clock and the
"sent" flag comes 3 clocks after its last bit. That's inferred from this one loop, and how those clocks divide inside the chip is
unknown. A second probe image then filled the screen with four other loops, eight times each. They weren't used for the model:

| Loop | Radio, ms | tidemu, ms | tidemu before, ms |
| --- | --- | --- | --- |
| in C | 45.43 | 45.43 | 37.58 |
| short | 39.63 | 39.63 | 33.48 |
| short, clearing the flag | 43.73 | 43.73 | 37.58 |
| short, looking for collisions | 43.01 to 43.09 | 43.03 to 43.10 | 36.21 |

**SPI write collisions.** On the TD-H3, two consecutive `MOV SPDR,#0` instructions gave `SPSR = C0` after the transfer
(SPISIF and WCOL). The same probe now gives C0 here too. Its checking loop then filled 1,000 rectangles without a
collision or a timeout, on the radio and here. The short loop writes sooner and leaves out the check.

As [S17] §§21.4.4 and 21.5.1 describe, a second write before the first bit replaces the pending byte. Once the first bit
starts, the chip discards the second write, sets WCOL and finishes the original transfer on time. tidemu reports the
collision as a note, so `expect-no-notes` catches it even if the firmware ignores WCOL. Both flags start at zero.
Reading SPSR and then reading or writing SPDR clears the flags seen in SPSR. We assume any flag that arrived between
those accesses survives.

Only Fsys/4 was timed. The model takes the other clock dividers from [S17] §21.4.1. It samples D/C at the write,
starts the first bit one system clock after the selected edge and delivers the byte after eight bus clocks.
The exact boundary for a collision hasn't been measured. The model covers polled master transfers to the screen.
It omits SPI interrupts, slave operation and the individual pin waveforms.

Pins, noise and the chip's serial number differ from the radio's. Most undriven pins in tidemu read 1. The keypad
below is an exception. The chip's serial number reads as all 0.

## TD-H3 keypad

**Observed on one radio.** A probe drove all six rows low and released them. With no key pressed the rows
read low and the columns high, even after enabling the CPU's pull-ups for about 18 µs. Holding `1`, `2` or
`3` lifted their shared row, unless a side key grounded the same column. Flashlight held with `1` and `3`
pulled down both its own column and PTT-A's. Using `2` in place of `3` pulled down PTT-B's instead.
A different probe recognized 20 individual presses of each of the 19 keys. It allowed about 18 µs for a
column to rise before testing the side keys. Neither probe measured a voltage.

**Circuit model.** Each pressed key connects a row to a column. A side key grounds its column. A driven
group settles immediately in the model. When switches join floating lines, they share charge in proportion
to their capacitances. Each line has 1 nF and each column another 100 pF and a 10 kΩ pull-up
([S1, sheet 2](sources.md)). Enabling a CPU pull-up with P0UP or P2UP adds a typical 32 kΩ in parallel
([S16, p. 35 and S17, §7.1](sources.md)). With no pull-up an isolated row keeps its last voltage.
The H8 models still settle immediately and read undriven rows high.

**Inferred timing.** A column grounded through one pressed key rises with a time constant of
10 kΩ × 2.1 nF = 21 µs. The default switching point of half the supply gives 14.6 µs to read high.
The datasheet guarantees a high at 0.7 of the supply, which would take 25.3 µs. The actual switching point,
component tolerances, leakage and recovery with several keys held are unknown. Contact bounce is left to
the input script.

To try the two switching points on the same firmware, use the local limehawk image from
[Try it](../README.md#try-it). Run from the repository root after building tidemu.

```sh
export TIDEMU_DOWNLOADS="$PWD/downloads"
target/release/tidemu --scenario scenarios/limehawk-0.71.1/menu.scn
target/release/tidemu --scenario scenarios/limehawk-0.71.1/menu.scn --key-high 0.7
```

The first run opens the receive menu. The second intentionally fails its screen check because
the firmware stays on the main screen. This tests how sensitive that scan is to an assumed input
level. It cannot predict whether another radio will miss a press.

## EEPROM data setup

`EEPROM I²C shortest` reports `tSU.DAT` for the AT24C64. The AT24C64D minimum is
100 ns ([S29](sources.md), DS20005937D, Table 4-3). A note warns when a sample is
under twice that time. The summary counts samples below the minimum separately.

The model measures from the last change of the master's SDA during SCL low to
the next rising clock edge. It includes address bits, write data and the master's
ACK or NACK after a read. A simultaneous change and rise gives zero. Holding the
same level gives no new sample. The chip's read data and ACK are excluded.
The measurement only counts once SCL falls again, since START or STOP could
still replace the data bit while SCL is high. The warning names the instruction
at this falling edge. Look back to the preceding rise to find the sampling edge.

The timestamps are instruction boundaries. They omit the delay from the register
write to the pin, the pull-up's rise time and the voltage threshold where the
chip samples SDA. Check those with a scope before relying on a small margin.

## FM broadcast on the TD-H3

The FM receiver and the U4 voice chip share P3.6. On a TD-H3 tested on 2026-12-28, the MCU read 0
on the released pin with its internal pull-up both off and on. FM was off. Limehawk also saw zeros,
including during reads from the FM chip. The voltage at the receiver and its input threshold are unknown.

By default a released wire rises, so firmware can read FM signal levels. With `--fm-sda-low` we assume
the **wire** stays low whenever the MCU lets go. This affects both devices and the MCU, on TD-H3 only.

- A master that releases SDA for a 1 cannot even make START. Active highs still work. Stock firmware
  can write the tuning registers and enable audio under either setting.
- The receiver can hold SDA low or release it. With the flag set the MCU samples zero in both cases.
  Even an unanswered address looks acknowledged, and a released final NACK asks for another byte.
- In [the stock FM test](../scenarios/stock-240625/fm.scn) software seek stops on 88.0 MHz.
  [With SDA low](../scenarios/stock-240625/fm-sda-low.scn) it goes on to 87.9 MHz.

In a [diagnostic capture](scenarios.md#capture-a-run), the `ack` in `rda_address` and the bytes in
`rda_read_byte` describe the receiver's response. `gpio_sample` records what the MCU read with a bit
instruction. A device pulling low wins on the simulated wire even if the MCU drives high. Output
pins still read back their latch.
This digital model cannot tell us the current during such overlaps, how fast edges move, or whether
FM audio works on a radio.

## Defaults worth knowing

| Part | Default | Why |
| --- | --- | --- |
| EEPROM write time | 2.5 ms | The datasheet allows 5 ms, but stock hangs at that and works on real radios. |
| Squelch | opens on signal strength alone | The real chip also checks noise and glitches. |
| Noise and glitch readings | fall in a straight line up to 25 dB above the noise | No document gives the curve. |
| Tone detection | instant | The datasheet says 75 to 125 ms. Set it with `tone-ms`. |
| Protected register writes | allowed up to three instructions after the unlock | The manual says the very next one, but the maker's bootloader waits longer. |
| FM tuning | 50 ms | From the RDA5807SP manual. |
| Battery | 2.058 mV per count | From the schematic's divider. A meter on two packs, taken out of one TD-H3, gave 2.063. |
| Voltage drop while transmitting | off | `--tx-sag-model default` guesses 0.25 Ω and 2 A at full power. |

## Not modelled

- sound, fading and interference
- bit errors in data messages, and data speeds other than 1200 baud
- a lock bit for the BK4819's frequency, because its datasheet doesn't have one
- hardware seek on the RDA5807
- DCS, voice-operated transmit and transmit audio on the AT1846S

An access to a chip register or memory address that tidemu doesn't know is listed at the end of the run.
