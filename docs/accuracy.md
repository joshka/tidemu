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

## CPU speed

Two clocks per machine cycle at 48 MHz, the fastest setting the datasheet gives. On limehawk's radio
one BK4819 register read takes 0.24 to 0.25 ms, against 0.23 ms here. A retune takes 0.98 ms, against 0.94.
So tidemu runs 3 to 7% fast on that code. No manual lists cycles per instruction, so the rest is unknown.
`--tsys-per-cycle` changes it.

Because of that, tidemu warns when a bus signal is within twice its datasheet minimum.

## FM broadcast on the TD-H3

On limehawk's radio, P3.6 always read 0 as an input, so nothing could be read from the FM chip. Stock and
NicFW both try to read it, and nobody has checked whether they manage. tidemu lets them. `--fm-sda-low`
gives limehawk's result.

## Defaults worth knowing

| Part | Default | Why |
| --- | --- | --- |
| EEPROM write time | 2.5 ms | The datasheet allows 5 ms, but stock hangs at that and works on real radios. |
| Squelch | opens on signal strength alone | The real chip also checks noise and glitches. |
| Noise and glitch readings | fall in a straight line up to 25 dB above the noise | No document gives the curve. |
| Tone detection | instant | The datasheet says 75 to 125 ms. Set it with `tone-ms`. |
| Protected register writes | allowed up to three instructions after the unlock | The manual says the very next one, but the maker's bootloader waits longer. |
| FM tuning | 50 ms | From the RDA5807SP manual. |
| Battery | 2.058 mV per count | From the schematic's divider. Nobody has compared it with a meter. |
| Voltage drop while transmitting | off | `--tx-sag-model default` guesses 0.25 Ω and 2 A at full power. |

## Not modelled

- sound, fading and interference
- bit errors in data messages, and data speeds other than 1200 baud
- a lock bit for the BK4819's frequency, because its datasheet doesn't have one
- hardware seek on the RDA5807
- DCS, voice-operated transmit and transmit audio on the AT1846S

An access to a chip register or memory address that tidemu doesn't know is listed at the end of the run.
