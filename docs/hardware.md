# Hardware

What tidemu emulates, and how the parts are wired. Labels in brackets, such as [S17], are explained in
[sources.md](sources.md). [Accuracy](accuracy.md) says how far to trust each part.

## Boards

All three radios use a Cmsemicon CMS80F261x, a fast 8051 running at 48 MHz, with 64 KB of flash and
4 KB of external RAM.

| Part | TD-H3 | TD-H8 rev B | TD-H8 rev A, TID-700 |
| --- | --- | --- | --- |
| Radio | BK4819 | BK4819 | AT1846S |
| FM broadcast | RDA5807 | unknown chip, stand-in | BK1080 |
| Screen | 128 × 128 | 160 × 128 | 160 × 128 |
| Font chip | GT21L16S2Y | same | not used |
| Settings | AT24C64 EEPROM | same | same |
| Voice prompts | separate chip, two wires | same | same |

## Pins

| Signal | TD-H3 | TD-H8 rev B | TD-H8 rev A |
| --- | --- | --- | --- |
| Keypad rows | P0.0–3, P2.6–7 | P1.4–7 | P1.4–7 |
| Keypad columns | P2.3–5 | P3.0–4, P1.1 | P3.0–4, P1.1 |
| LCD data/command, reset | P0.6, P0.7 | P0.7, P0.3 | P0.7, P0.3 |
| Font select, clock, in, out | P1.4, P1.7, P3.7, P1.5 | P0.0, P0.6, P3.7, P0.1 | – |
| EEPROM clock, data | P1.6, P5.0 | P4.4, P4.5 | P4.4, P4.5 |
| FM clock, data | P3.7, P3.6 | P2.3, P2.2 | P2.3, P2.2 |
| Radio data, select, clock | P5.2, P5.3, P5.4 | P2.5, P2.6, P2.7 | P2.5, P2.4, P2.6 |
| Battery ADC channel | 8 (P3.4) | 12 (P4.0) | 12 (P4.0) |
| Audio amplifier | P4.3 | P5.3 | P5.3 |

The receive and transmit path switches are on when low. On the TD-H3 they are P4.4 and P4.5 for VHF
receive and transmit, and P5.5 and P4.7 for UHF. Transmit power is the duty of PWM channel 1, out of 200.

`src/boards.rs` has the full wiring. Each run lists any pin the firmware used that the board
description doesn't name.

## Screen

The controller is an ST7735S mounted on its side. Two things surprise people:

- Stock sends two-byte column and row addresses where the datasheet asks for four. It only draws correctly
  if the controller takes each byte as it arrives.
- The panel swaps red and blue, so tidemu does too. `expect-screen` hashes what you would see and
  `expect-wire-screen` hashes what the firmware sent.

## Bootloader

The dump that circulates is missing its first byte, 0x02. `--boot-fix` adds it. Hold PTT-A at power-on
and the bootloader looks for a host on the cable before it starts the app:

1. The radio sends `A5` for about 0.4 seconds, then starts the app if no host answers.
2. The host sends an `A0` frame, and the radio erases the app. Bytes sent during the erase, about 0.4
   seconds, are lost.
3. The host sends the image in 32-byte `A1` blocks. The radio answers each with `A3`.
4. The last block is sent as `A2`, and the radio restarts.

`--flash IMAGE` plays the host. Each frame is the type, a two-byte block number, a sum of the data bytes,
then the data.

## Telling the emulator from a radio

Reading external addresses 0xEF00 to 0xEF03 returns `H3EM`, and writes there do nothing. Firmware built
only for tidemu can check for both before it does something that would be unsafe on a radio.

## Transmit rules

`expect-tx-safety` checks a run against these rules. They are cautious choices made for the TD-H3, not
the maker's. Stock breaks several of them, and NicFW is quicker than rule 5 allows.

| Rule | Checked by |
| --- | --- |
| 1. A build with transmit turned off never enables a transmit path, amplifier power or the chip's transmitter. | `expect-no-tx` |
| 4. The frequency doesn't change from the time a transmit path goes on until it goes off, and the path matches the frequency's band. | `expect-tx-safety` |
| 5. To start: one transmit path on, power at 1, then raise power by at most one step per millisecond. | `expect-tx-safety`; add `hold 15` to require 15 ms before the rise |
| 6. To stop: power to 0, transmitter off, then the path off. A transmit path is never on together with another path. | `expect-tx-safety` |

The numbers have gaps because the missing rules are about how firmware is built, which an emulator can't
see. For comparison:

- NicFW 2.52.20 starts raising power about 10.8 ms after the path goes on, one step per 0.66 ms. That's in
  emulation, so the real times may differ.
- Stock 240625 sets power to 120 before it switches from receive to transmit, and keeps it set afterwards.

`expect-no-tx` counts the BK4819's transmit bit alone. Some firmware sets that bit to play beeps with
the amplifier off, so start the check after the beep.
