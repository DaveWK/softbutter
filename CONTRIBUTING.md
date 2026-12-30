# Contributing

`cargo test` runs the tests that need no display. On Linux, the display tests are run one at a time on
a display of their own, not on your desktop. `.github/scripts/linux.sh` shows how CI does that.

## WebAssembly

### Automated browser tests

Install Firefox and geckodriver or Chrome and ChromeDriver. Put the matching
driver on your PATH. The test runner must match the version of `wasm-bindgen`
resolved for this checkout.

```sh
rustup target add wasm32-unknown-unknown
version=$(cargo tree --target wasm32-unknown-unknown --depth 1 --prefix none -e normal |
  awk '$1 == "wasm-bindgen" {print substr($2, 2)}')
cargo install wasm-bindgen-cli --version "$version" --locked

export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner
cargo test --target wasm32-unknown-unknown --test web --test web_worker
```

To select a browser explicitly, prefix the test command with
`GECKODRIVER="$(command -v geckodriver)"` or `CHROMEDRIVER="$(command -v chromedriver)"`.
The browser tests check alpha readback, damage clipping and buffer history.
The worker test presents and reads back an `OffscreenCanvas` without a document.

With atomics, a program's memory can be shared between threads, and a canvas doesn't
take pixels from shared memory. To test that path, keep the test runner set and link
with shared memory. Atomics alone don't make it shared.

```sh
rustup toolchain install nightly --component rust-src --target wasm32-unknown-unknown
flags="-Ctarget-feature=+atomics,+bulk-memory -Clink-arg=--shared-memory"
flags+=" -Clink-arg=--import-memory -Clink-arg=--max-memory=1073741824"
for symbol in __heap_base __wasm_init_tls __tls_size __tls_align __tls_base; do
  flags+=" -Clink-arg=--export=$symbol"
done
RUSTFLAGS="$flags" cargo +nightly test -Zbuild-std=panic_abort,std \
  --target wasm32-unknown-unknown --test web --test web_worker
```

### Interactive examples

```sh
cargo install wasm-server-runner
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-server-runner \
  cargo run --target wasm32-unknown-unknown --example winit
```

Open the printed link in a browser.

## Pixel layout and clipping under UEFI

The QEMU smoke test boots an x86-64 UEFI application under OVMF. It uses
Softbutter's `Pixel` and rectangle clipping code to draw through the Graphics
Output Protocol (GOP), then reads back 35 pixels after each of three updates.
This covers padded rows, partial damage and fully clipped damage. Softbutter
still has no UEFI window backend.

On Fedora, install `qemu-system-x86-core` and `edk2-ovmf`, then run

```sh
rustup target add x86_64-unknown-uefi
bash tests/uefi/run.sh
```

Set `OVMF_BIOS` if the combined OVMF firmware image is installed elsewhere.
Success prints `SOFTBUTTER_GOP_PASS 105 RGB comparisons` and returns zero.
The guest uses QEMU-specific debug ports and is intended only for emulation.

## Android

To run the Android-specific example on an Android phone:
```sh
cargo apk r --example winit_android
# or
cargo apk r --example winit_multithread_android
```
