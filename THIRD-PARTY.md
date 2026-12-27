# Third-party material

tidemu's own code is MIT or Apache-2.0. This lists what it took from other projects.

| From | Used for | Licence |
| --- | --- | --- |
| [Dual Tachyon's uv-k5-firmware](https://github.com/DualTachyon/uv-k5-firmware), as carried in [egzumer's version](https://github.com/egzumer/uv-k5-firmware-custom). Copyright 2023 Dual Tachyon | BK4819 register and bit names, the CTCSS frequency formula and the DCS code word, in `src/chip/bk4819.rs` | Apache-2.0 |
| OneOfEleven's `am_fix.c`, as carried in [armel's version](https://github.com/armel/uv-k5-firmware-custom) and listed by limehawk. Copyright 2023 OneOfEleven | the gain of five front-end settings, in `src/chip/bk4819.rs` | Apache-2.0 |
| [limehawk's td-h3-fw](https://github.com/limehawk/td-h3-fw), commit c82e4bc. Copyright 2026 Limehawk | receiver settling times and other measurements from real radios; the pictures in the README and the releases show its screens | MIT |

These were used as descriptions of how the hardware behaves. The code is new.

- NicFW's published source has no licence. It was read to learn how it uses the hardware, and nothing was copied.
- OpenGD77 (GPL) and HamShield (AGPL) were only compared with the AT1846S guide.
- The scenarios contain hashes of screens that stock firmware and NicFW draw, and a few bytes of settings. They contain no
  firmware, fonts or pictures from either.

`deny.toml` holds the licences allowed for Rust dependencies.
