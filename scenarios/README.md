# Scenarios

Each folder holds scripted runs of one firmware image: keys, signals and serial bytes go in, and the
script says what must come out. They pin how the emulator behaves, so a change that alters it shows up.

The images aren't here, only hashes of the screens they draw. Set `TIDEMU_IMAGES` to a folder laid out
as the `app` and `font` lines expect. Without it these scenarios are skipped, except `synthetic/`,
which runs two small programs from `tests/fw/`.

```sh
make test-scenarios
tidemu --scenario FILE.scn --update   # record new screen hashes; look at the PNGs in $TIDEMU_OUT first
```

A changed hash isn't always a bug. Look at the PNG, then decide whether the emulator or the
expectation is wrong. The format is described in [docs/scenarios.md](../docs/scenarios.md).
