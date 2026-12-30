# Scenarios

A scenario is a text file that runs one firmware image and checks what it does:

```text
app     ${DOWNLOADS}/td-h3-fw-0.71.1.bin
eeprom  blank
seconds 6
signal  3-4.5:146.520:-70
expect-tuned 2.5 146.520
expect-pin   3.0-3.5 AMP 1
expect-screen 4.0
```

```sh
tidemu --scenario FILE.scn             # PASS or FAIL for each file
tidemu --scenario FILE.scn --verbose   # every check
tidemu --scenario FILE.scn --update    # record the screen hashes
tidemu --scenario scenarios/*/*.scn --jobs 4
```

Write `expect-screen` without a hash, then run `--update` to fill it in. A screen that doesn't match is saved
as a PNG in `$TIDEMU_OUT` (default `/tmp/tidemu-out`). Look at it before you update the hash.

Paths are relative to the scenario file, and can start with a folder from the environment:

| In the file | Variable | When it isn't set |
| --- | --- | --- |
| `${IMAGES}` | `TIDEMU_IMAGES` | the scenario is skipped |
| `${DOWNLOADS}` | `TIDEMU_DOWNLOADS` | the scenario is skipped |
| `${BUILD}` | `TIDEMU_BUILD` | an error |

## Lines

Times are in seconds. A window is written `T0-T1`.

`expect-no-writes apc` checks that both bytes of PWM1 duty stay zero. Writing zero is
allowed. A brief nonzero duty fails even if the firmware clears it immediately.
Use `expect-pwm` for a single reading. The no-write and transmit checks include
every power-on in a scenario. Each battery removal resets the chip, so an earlier
tune cannot satisfy a frequency check on the next start. With FROM, `expect-no-tx`
and `expect-tx-safety` also check the state already in effect then. If the battery comes out
at exactly FROM, the start before it doesn't count.

For a read-only image, check both the EEPROM bus and the final settings. This example
starts with blank memory and a two-byte marker, then boots twice.

```text
app ${BUILD}/firmware.bin
eeprom-set 1FF0 85 58
seconds 4
power-cycle 2
expect-no-writes eeprom-data
expect-no-writes eeprom
expect-eeprom 1FF0 85 58
```

`eeprom-data` counts each write data byte the device accepts into its page buffer,
including a byte it later discards or a repeated write of the same value. Setting
the address for a read and clocking out read data are allowed. `eeprom` checks
addresses programmed at STOP. Both checks cover the entire scenario across power cycles.
The model updates memory at STOP and uses tWR to delay the next access. A power cycle
keeps that memory and discards any uncommitted page and remaining busy time.
This cannot predict which bytes survive an actual power loss during programming.

```text
app       ${IMAGES}/td-h3/stock/240625.bin
board     td-h8b                          # optional: td-h3 (default) | td-h8b | td-h8a (tid-700)
font      ${IMAGES}/td-h3/font-rom/fontchipdump.bin   # optional
eeprom    blank | FILE                    # default blank (0xFF)
boot      FILE [fix]                      # optional bootloader (fix = prepend 0x02)
adc       8=0xD00
seconds   8
key       4.5 menu 0.2                    # time, key, hold seconds (write # as "hash", * as "star")
signal    4-6:136.050:-70                 # as --signal
uart1     5.0 30 00                       # hex bytes queued at a time
eeprom-set 0000 00 DB BA 00               # patch EEPROM bytes (hex address) before boot
expect-no-writes eeprom 1F50-1F7F          # no EEPROM write committed in a range
expect-no-writes eeprom-data              # no write data accepted, even without STOP
model     cdcss-needs-ctc1                # opt-in model switches (chip/bk4819.rs)
expect-wire-screen 4.75 9f3c0d2a11e4b7c8   # same mapping, hash before panel colour conversion
expect-screen  4.75 9f3c0d2a11e4b7c8      # FNV-1a 64 of the glass (RGB565; 128×128, H8 160×128)
expect-drive    4.0-4.2 AMP 1             # MCU starts driving high (0 low, 1 high, z released)
expect-no-drive 0-8 VHF-TX-EN 0          # no transition to driven low
expect-pin     4.0-4.2 AMP 1              # legacy transition (0 includes released)
expect-no-pin  6.5-8 AMP 1                # no such transition inside the window
expect-level   7.5 AMP 0                  # output level at a time
expect-uart1   "lcd ok"                   # UART1 output contains this text (\n escapes)
expect-uart1-count 1 "tx refused"        # UART1 output contains this text exactly N times (0: never)
expect-uart1-count 6-7.5 1 "tx refused"  # the same for the text that is sent between those times
expect-uart1-hex 3.0 30 00 FF             # bytes appear in UART1 output by this time
uart0     5.0 41 54                       # hex bytes queued on UART0 (BLE module) RX at a time
expect-uart0-hex 3.0 4F 4B                # bytes appear in UART0 output by this time
expect-no-notes                           # no divergence notes, no unknown SFRs, no resets
uart0-overrun                             # UART0 loses a byte due while RI is set (default: it waits)
expect-uart0-lost 1 999                   # bytes lost that way, at the end: MIN MAX
uart1-overrun, expect-uart1-lost MIN MAX  # the same on UART1: lost when the ISR is held off
expect-no-unknown-sfr                     # no unmodelled SFR accesses or notes (resets allowed)
expect-no-writes bk|eeprom|apc            # none of: BK4819 writes, EEPROM writes, APC duty
expect-tx-safety [FROM] [hold MS]       # TX rules 4-6 (4: no REG_38/39 write in key-down, TX band = TX path) (hold: APC ≤ 1 for MS after the TX path goes low) over the run: one path at a time, APC only with one TX path,
                                          # no RX path while transmitting, APC ≤ 1 step/ms (from FROM s, default 0)
expect-no-tx [FROM]                       # no TX path enabled, APC 0, RF chip never in TX (TX rule 1)
expect-assumption-max KEY N              # unverified model assumption KEY relied on ≤ N times (assumptions::ASSUMPTIONS)
tsys-per-cycle 1.5                       # CPU cycle cost (default 2)
eeprom-nack ADDR T0-T1                    # reads that start at ADDR (hex) are not acknowledged between T0 and T1 s
eeprom-twr MS                             # AT24C64 write-cycle time (default 2.5 ms; 0 = instant)
expect-pwm    3.0 0 1000                  # PWM channel duty register (16-bit, XSFR 0xF140 + 2·CH) at T; 0 = H3 backlight, 1 = APC
delay     6.0 500                         # from T, main code is held for MS ms; interrupts keep running
stall     6.0                             # the CPU hangs in place from T (timers and WDT run on; a reset ends it)
adc-dead  6.0-7.5                         # battery readings started in the window never finish (the conversion never ends)
jack-ptt  6.0-7.5                         # jack PTT pulls P1.1 low in the window (only seen while P1.1 is GPIO)
ble-link  2.0-9.0                         # BLE host connected: P4.0 high in the window, low otherwise
power-cycle 6.0                          # battery out/in: cold reset. The EEPROM array, UART1 log, held keys and PTT, and notes carry on
expect-eeprom 195E 92                     # EEPROM holds these bytes (hex) at the end; `expect-eeprom 6.0 195E 92`: at T (needs the '.')
expect-tuned   6.0 145.512                # BK4819 REG_38/39 frequency at a time (MHz)
expect-u4      5-6 61                     # U4 voice-chip wire byte (P4.2 rising, MSB first) in a window
fsk       8.0 64 48 49 00                # an FSK frame (hex bytes) on the air, sync at T (chip/bk4819.rs)
expect-fsk-tx 9-12 66                    # an FSK frame starting with these bytes finished sending in the window (expect-no-fsk-tx: none)
dtmf      8.0 123#                        # DTMF digits on the air from T (100 ms on/100 ms off each)
noise-floor -120                         # no-signal level, dBm (default -125)
jitter    3                               # ±dB RSSI jitter, hashed from frequency and sweep count
settle-us 1000                            # simple step in place of the measured climb: REG_67 reads the floor this long after a REG_38/39 write
fm-sda-low                               # on TD-H3, released P3.6 stays low on the FM/U4 wire
key-high 0.7                             # TD-H3 keypad threshold as a fraction of the supply (default 0.5)
sdio-rise-us 1.9                         # how long the BK4819's data line takes to rise (TD-H3 default 0.55; 0 = at once)
rssi-climb                                # the measured climb, now the default; overrides settle-us
tone-ms   125                             # CTCSS/CDCSS detector response time (datasheet: 75, at most 125)
settle-stale                              # while settling, REG_67 reads the previous frequency's level instead
fc-any-path                               # the frequency counter also hears a carrier whose antenna path is off
skirt                                     # REG_67 off-channel skirt keyed on REG_43 (else the ±width box)
log-rssi                                  # print each REG_67 read with the µs since the last retune
expect-bk-write-count 2-4 38 >= 80        # at least N (or <= N: at most) writes to REG in a window
tone      8.0 1050 2                      # single tone T Hz SECS on the air (SelCall detect, e.g. NOAA 1050 Hz alert)
voice     8.0-9.5 0x0300                  # BK4819 REG_64 voice amplitude in a window (stock software VOX)
ste       8.0 | 8.0-8.25                  # 55 Hz tail: REG_0C bit 11 (default 0.25 s, stock's TX tail)
expect-bk-write 8-9 30 BDF1               # a BK4819 register write (hex) in a window (expect-no-bk-write: none)
expect-bk-read  8-9 0B 0100               # a BK4819 register read returning VALUE (or any value: *) in a window
expect-no-bk-read 8-9 02                  # no read of REG in a window
expect-beep    6-7 1500-1800 20-30        # a P4.6 beep starting in the window, Hz range, ms range
expect-audible 9.0 1                      # speaker audible (amp ∧ a source; src/audio.rs) at a time
battery   10-70 3300-3000                 # battery ADC ramp (ch 8), raw counts; holds RAW1 after T1
tx-sag    60                              # battery counts lost while the BK4819 transmits
tx-sag-model default | 150:1750:20        # TX load sag: R mΩ, I mA at full APC duty, τ ms (battery.rs)
fm-station     88.0:40                    # RDA5807 broadcast station MHZ:RSSI (REG_0B[15:9], 0-127)
expect-rda     7-8 03 2058                # an RDA5807 register write (hex reg, hex value) in a window
expect-fm      9.0 88.0 audible           # RDA5807 tuned MHz at a time, and audible|muted|off
```

`fm-sda-low` or the command-line flag `--fm-sda-low` enables the [low FM data line](accuracy.md#fm-broadcast-on-the-td-h3)
for the whole run, including power cycles. The default is pulled up.

`key-high` takes a fraction greater than 0 and less than 1. It applies to TD-H3 boards only.
`--key-high` on the command line overrides the scenario for the entire run, including power cycles.
See [keypad timing](accuracy.md#td-h3-keypad) for a comparison.

## Watched pins

Use the names in the board's `watched` table in `src/boards.rs`. Both
`expect-drive FROM-TO NAME 0|1|z` and `expect-no-drive FROM-TO NAME 0|1|z` check **transitions**
within an inclusive window in seconds. The state is what the MCU drives. A `0` is driven low,
`1` is driven high, and `z` means the MCU has released the pin (high impedance). External circuitry
determines the voltage of a released line.

Pins start released, so there is no initial `z` event. The first instruction can drive a pin at time
zero. Writing its current state again or changing an input's latch produces no transition. A reset
or `power-cycle` releases outputs and the drive history spans all boots.

For example, when the watchdog interrupts firmware holding both active-low transmit enables high,
check that the MCU releases them and never drives them low during a five-second run.

```text
expect-drive    0-5 VHF-TX-EN z
expect-drive    0-5 UHF-TX-EN z
expect-no-drive 0-5 VHF-TX-EN 0
expect-no-drive 0-5 UHF-TX-EN 0
expect-no-tx
```

A pin held low since before the window has no new low transition. Use `expect-no-tx` for the
transmit path, power control and radio chip together.

The legacy `expect-pin` and `expect-no-pin` check changes in “driven high” after time zero.
Both a driven low and a release count as `0`. A high-to-released transition therefore matches
`expect-pin … 0`, while a released-to-low transition is invisible to it. `expect-level` samples
the same two-state value at a time. Legacy pin events start over on `power-cycle`.

For a headless `--app` run, `--log-drives` prints the three states and `--log-pins` retains the
legacy values. `--trace-bk` adds `[drive]` lines alongside `[pin]` lines, including in scenarios.
`--trace-io` also prints `[drive]` lines during an `--app` run.

## Capture a run

`--diagnostic-out FILE` writes one JSON object per line. The first describes the run. The rest are events, each with a
sequence number and the emulated clock:

- keys pressed and released
- watched drive transitions (`gpio_drive` records port, bit, name and drive as `"0"`, `"1"` or `"z"`)
- radio tuning and signal readings
- traffic to the FM chip, and what the CPU read from its data pin
- how many pixels were drawn in each millisecond

The last line says whether the run finished, and how many events were dropped after the first 250,000. The file
contains the paths you passed, so check it before sharing.
