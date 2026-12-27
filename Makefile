# SPDX-License-Identifier: MIT OR Apache-2.0
TIDEMU := target/release/tidemu
LIMEHAWK := 0.71.1
LIMEHAWK_SHA256 := 2540c8096c473fc77520612be8b64326f212be75f1d1db8629cae59c76e4dd34
export TIDEMU_DOWNLOADS ?= $(CURDIR)/downloads

.PHONY: build test test-scenarios fetch-limehawk workbench test-workbench

build:
	cargo build --release

test:
	cargo test --release

test-scenarios: build target/fw/tx-ramp.bin target/fw/ble-echo.bin
	$(TIDEMU) --scenario scenarios/*/*.scn

# The desktop app. Loads limehawk's firmware unless IMAGE names another file.
IMAGE ?= downloads/td-h3-fw-$(LIMEHAWK).bin
workbench: $(IMAGE)
	cargo run --release --manifest-path workbench/Cargo.toml -- "$(IMAGE)"

test-workbench: fetch-limehawk
	cargo test --manifest-path workbench/Cargo.toml --locked

# Test programs for the emulator only. Never flash them.
target/fw/tx-ramp.bin: tests/fw/tx_ramp.c
target/fw/ble-echo.bin: tests/fw/ble_echo.c
target/fw/tx-ramp.bin target/fw/ble-echo.bin:
	@mkdir -p target/fw
	sdcc -mmcs51 -o $(basename $@).ihx $<
	makebin -p $(basename $@).ihx $@

# limehawk's TD-H3 firmware: MIT, https://github.com/limehawk/td-h3-fw
fetch-limehawk: downloads/td-h3-fw-$(LIMEHAWK).bin
downloads/td-h3-fw-$(LIMEHAWK).bin:
	@mkdir -p downloads
	curl -fsSL -o $@.part https://github.com/limehawk/td-h3-fw/releases/download/v$(LIMEHAWK)/td-h3-fw-$(LIMEHAWK).bin
	echo "$(LIMEHAWK_SHA256)  $@.part" | shasum -a 256 -c -
	mv $@.part $@
