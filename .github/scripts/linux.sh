#!/usr/bin/env bash
set -euo pipefail
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET
export PATH="$HOME/.cargo/bin:$PATH" RUSTDOCFLAGS=-Dwarnings
# Keep the four feature builds within the hosted runner's disk budget.
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
toolchain=${1:?expected stable or nightly}

# Weston and Xvfb own their displays. Do not use the WSLg desktop.
runtime=$(mktemp -d)
XDG_RUNTIME_DIR="$runtime" weston --no-config --backend=headless --shell=kiosk-shell.so \
    --renderer=pixman --socket=wayland-test --idle-time=0 &
server=$!
trap 'kill "$server" 2>/dev/null || true' EXIT
for _ in {1..100}; do
    if [[ -S "$runtime/wayland-test" ]]; then break; fi
    kill -0 "$server"
    sleep 0.1
done
test -S "$runtime/wayland-test"

for features in kms,x11,x11-dlopen,wayland,wayland-dlopen x11,x11-dlopen wayland,wayland-dlopen kms,winit/default; do
    echo "::group::Testing $features"
    flags=(--no-default-features --features "$features")
    cargo test "${flags[@]}"
    cargo test "${flags[@]}" --example raytracing
    cargo test "${flags[@]}" --release --lib
    if [[ $features == *x11* ]]; then
        xvfb-run -a cargo test "${flags[@]}" --test display -- --ignored --exact x11
        SOFTBUTTER_TEST_WIRE=1 xvfb-run -a -s "-screen 0 1024x768x24 -extension MIT-SHM" \
            cargo test --release "${flags[@]}" --test display -- --ignored --exact x11
    fi
    if [[ $features == *wayland* ]]; then
        XDG_RUNTIME_DIR="$runtime" WAYLAND_DISPLAY=wayland-test \
            cargo test "${flags[@]}" --test display -- --ignored --exact wayland
    fi
    if [[ $toolchain == stable ]]; then
        cargo clippy --all-targets "${flags[@]}" -- -Dwarnings
        cargo doc --no-deps --document-private-items "${flags[@]}"
    fi
    echo "::endgroup::"
done
