# tidemu workbench

A desktop app that runs TD-H3 firmware in tidemu and shows what it does to the hardware behind the screen.
It never opens a serial port or touches a real radio.

From the top of the repository:

```sh
make workbench                    # with limehawk's firmware
make workbench IMAGE=my-build.bin
```

Stock firmware and NicFW draw text from the radio's font chip. Give a dump of it with `--font`:

```sh
cargo run --release --manifest-path workbench/Cargo.toml -- stock.bin --font fontchip.bin
```

The radio starts with blank settings. To start with yours, give an 8 KB copy of the radio's settings memory:

```sh
cargo run --release --manifest-path workbench/Cargo.toml -- my-build.bin --eeprom settings.bin
```

Every firmware you load starts from that copy. The file is never written.

To load another firmware, click the file name, press ⌘O or drop a file on the window. If the file can't be a
firmware image, the current radio keeps running.

## What it shows

- **Left:** the screen, keypad and output lines. A key stays down as long as you hold it. The computer's keyboard works
  too, with [the same keys as the terminal interface](../docs/interface.md#keys).
- **Middle:** the last 60 seconds as a trace, and below it the radio chip's register changes, with repeated reads
  folded together. Point at the trace to read values at that moment, and click to hold it still.
- **Right:** the signal at the antenna, how the radio chip behaves after a retune, the
  [FM data pull-up](../docs/accuracy.md#fm-broadcast-on-the-td-h3), battery and speed.
  Turn the pull-up off to keep the wire low when released. Reload the image to start in that condition.

**Assumptions**, beside Register Changes, lists the modelling choices this run relied on, least certain first.
A crossed circle means sources disagree, an empty one that nobody has checked, a half one that it's documented, and a
full one that it was seen on a radio.

An amber "Still receiving" beside the frequency means the firmware changed frequency without restarting the receiver, so the
chip is still on the old one.

Blue is what you did. Teal is what the chip offered or the firmware read. White, or black in the light theme, is what the
firmware wrote.

## Limits

- It runs the TD-H3 only. Use `tidemu --tui` for the other radios.
- Settings changed while the radio runs aren't saved.
- There's no packaged app yet, only the build from source.
- It's developed on a Mac and hasn't been tried on Linux or Windows. CI runs its tests on Linux without a window.

## Development

`make test-workbench` boots limehawk's firmware and checks keys, signals and the trace. Debug builds can draw a picture
without opening a window:

```sh
cd workbench && cargo build
target/debug/tidemu-workbench ../downloads/td-h3-fw-0.71.1.bin --snap live.png --scene live --scale 2 --theme dark
```

The scenes are `live`, `cursor`, `assumptions` and `picker`. `TIDEMU_APPEARANCE=dark` or `light` overrides the system's
appearance.

The interface is built with [Rune](https://github.com/anomalyco/rune) (MIT), which embeds fonts under the SIL Open Font License.
