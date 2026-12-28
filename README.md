# tidemu

tidemu runs the firmware of TIDRADIO handheld radios on your computer: the TD-H3, the TD-H8 and the
TID-700. It emulates the 8051 microcontroller and the chips around it, so an unmodified firmware
image boots, draws its screen, reads the keypad and tunes the radio chip.

![tidemu's terminal interface: a radio receiving on 146.520 MHz, then its menu, then its band scope showing four signals](https://github.com/joshka/tidemu/releases/download/v0.1.0/tidemu-scope.gif)

*[limehawk's open TD-H3 firmware](https://github.com/limehawk/td-h3-fw) in tidemu. The band scope shows four
signals that exist only on the command line.*

Use it to try a change before flashing it, see why a screen is wrong, or test squelch, scanning and
transmit order in CI. You can script signals, tones, battery voltage and key presses. The same input
always gives the same result.

It's accurate where somebody has measured a radio, and says so where nobody has. Every run ends with a
list of the guesses it relied on. A firmware that works here still needs testing on a real radio.

## Try it

limehawk's firmware is MIT licensed and needs no other files:

```sh
git clone https://github.com/joshka/tidemu && cd tidemu
make fetch-limehawk
cargo run --release -- --app downloads/td-h3-fw-0.71.1.bin --adc 8=3700 \
  --signal 0-:146.520:-70 --tui
```

`--tui` opens the radio in your terminal, with the keypad on your keyboard and mouse. See
[the interface guide](docs/interface.md). Leave it out to run without a screen and save a picture:

```sh
cargo run --release -- --app downloads/td-h3-fw-0.71.1.bin --adc 8=3700 \
  --signal 2-:146.520:-70 --keys '4:menu+ 4.2:menu-' --seconds 6 --png menu.png
```

| Receiving | Scanning | Menu | Band scope |
| --- | --- | --- | --- |
| ![Receiving a −70 dBm signal on 146.520 MHz](https://github.com/joshka/tidemu/releases/download/v0.1.0/screen-receive.png) | ![A scan stopped on 146.520 MHz](https://github.com/joshka/tidemu/releases/download/v0.1.0/screen-scan.png) | ![The receive menu](https://github.com/joshka/tidemu/releases/download/v0.1.0/screen-menu.png) | ![The band scope with four signals](https://github.com/joshka/tidemu/releases/download/v0.1.0/screen-band-scope.png) |

`tidemu --help` lists every option.

## Workbench

[The workbench](workbench/README.md) is a desktop app that shows why a TD-H3 firmware does what it does. Keys,
tuning, signal strength, squelch, audio, screen writes and radio chip registers share one time axis:

![The workbench: the radio and its keypad on the left, a trace of the radio chip in the middle, signal and battery controls on the right](https://github.com/joshka/tidemu/releases/download/v0.2.0/workbench.png)

```sh
make workbench                    # with limehawk's firmware
make workbench IMAGE=my-build.bin
```

It's developed on a Mac. It's a separate crate, so building tidemu doesn't build the app.

## Other firmware

tidemu contains no TIDRADIO or NicFW code. Bring your own copy of the image:

| Radio | Option | Firmware that boots |
| --- | --- | --- |
| TD-H3 | `--board td-h3` (default) | stock 240625 and 250317, [NicFW](https://github.com/nicsure/nicFW_H3_2.5) 2.52, limehawk |
| TD-H8 rev B ("4829" builds) | `--board td-h8b` | stock 250510, 250712 and 250905 |
| TD-H8 rev A (2023 builds) | `--board td-h8a` | stock 230830 and 230923 |
| TID-700 | `--board tid-700` | stock 220919B |

Stock and NicFW draw text from a font chip on the board. Pass a dump of it with `--font`, or the text
is missing.

## What it can do

- **Script a test.** A [scenario](docs/scenarios.md) sets up signals and keys, then checks screens, pins,
  serial output and chip registers.
- **Check that transmitting is safe.** `expect-tx-safety` fails if the amplifier is on with no transmit path,
  if the frequency changes while transmitting, or if power rises too fast. See
  [the rules](docs/hardware.md#transmit-rules).
- **Look inside.** Trace the radio chip, EEPROM, LCD and audio, profile the code, time the main loop, or
  [capture everything as JSON lines](docs/scenarios.md#capture-a-run).
- **Connect your programming software.** `--uart1-tcp` puts the programming cable on a TCP port.
- **Use it from Rust.** The `tidemu` crate has the CPU, the chips and a `Session` type for building a front end.

## What it doesn't do

- Play sound. It works out whether the speaker would be on, and how long beeps last.
- Promise the timing of every radio. Instruction times come from one TD-H3, and some are
  [inferred](docs/accuracy.md#cpu-speed).
- Model every feature of the radio chips. [Accuracy](docs/accuracy.md) lists what's measured, documented
  and guessed.

## Development

```sh
make test            # unit tests; scenarios run when their images are available
make test-scenarios  # needs SDCC for the two synthetic test programs
```

- [Hardware](docs/hardware.md): what's on each board and how it's wired
- [Accuracy](docs/accuracy.md): what the model is based on
- [Sources](docs/sources.md): the datasheets and projects behind it

## Credits and licence

tidemu started inside a private project to write new firmware for the TD-H3, and became its own
repository once it was useful alone.

The receiver timing comes from measurements that limehawk made on real radios and published. Much of what's
known about the BK4819 radio chip comes from the Quansheng UV-K5 firmware community.
[THIRD-PARTY.md](THIRD-PARTY.md) lists what was used from each.

Licensed under [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your option. This project isn't
connected with TIDRADIO.
