# Softbutter

**I Can't Believe It's Not SoftBuffer!**

Softbutter is a fork of [softbuffer](https://github.com/rust-windowing/softbuffer), which its
maintainers at `rust-windowing` wrote and still develop. It starts from their `master` branch after
0.4.8 and adds fixes that aren't in a softbuffer release. [What's different](#whats-different-from-softbuffer)
lists them. Please report problems with Softbutter here and not to softbuffer.

It isn't a drop-in replacement for softbuffer 0.4: the API is that of softbuffer's `master` branch,
which has breaking changes. See the [changelog](CHANGELOG.md).

Render an image on the CPU and show it on a window in a cross-platform manner.

There exist many libraries for doing realtime rendering on the GPU, such as `wgpu`, `blade`,
`ash`, etc. This is often the sensible choice, but there are a few cases where it makes sense to
render on the CPU, such as for learning purposes, drawing simple 2D scenes or GUIs, or as a
fallback rendering path when a GPU isn't available. Softbutter allows you to do this.

To use Softbutter, first create a window using `winit`, `sdl3`, or any other crate that provides a
[`raw_window_handle::HasWindowHandle`].

Next, you create a [`Context`] and [`Surface`] from that window, and can now call
[`Surface::next_buffer()`] to get a [`Buffer`] that you can draw into. Once you're done drawing, call
[`Buffer::present()`] to show the buffer on the window.

Note that Softbutter only provides the `&mut [...]` buffer, it does not provide any rendering
primitives for drawing rectangles, circles, curves and so on. For that, you'll want to use crates
like [`tiny-skia`](https://docs.rs/tiny-skia/) or [`vello_cpu`](https://docs.rs/vello_cpu/).

[`raw_window_handle::HasWindowHandle`]: https://docs.rs/raw-window-handle/0.6.2/raw_window_handle/trait.HasWindowHandle.html

## How it works

Most platforms have a compositor of some sort (WindowServer on macOS, Desktop Window Manager on
Windows, the Wayland compositor, etc). This is a separate process that applications communicate
with over IPC, and it is responsible for taking the various surfaces that applications send to it
and mash ("composite") them together in the right way to render the user's desktop on the
connected monitors.

The role of Softbutter then is to create a shared memory region (i.e. [`Buffer`]) that can be
written to from the CPU, and then handed to the compositor (in [`Buffer::present`]). Softbutter
keeps a set of buffers around per surface to implement double-buffering (depending on platform
requirements).

Softbutter strives to present buffers in a zero-copy manner. One interesting wrinkle here is that
the compositor is often GPU-accelerated, so on platforms without a unified memory architecture,
some copying is inherently necessary (though when possible, it is done in hardware using DMA).

## What's different from softbuffer

| Platform | Change | From |
| -------- | ------ | ---- |
| Wayland  | A window that is covered no longer blocks the program's other windows. | Softbutter |
| Wayland  | Rows with padding fit in the shared memory in debug builds. | Softbutter |
| Wayland  | Returns an error when the shared memory can't grow, instead of writing out of bounds. | [#387](https://github.com/rust-windowing/softbuffer/pull/387) by huangrui |
| Windows  | Presents whole frames through a DXGI swap chain, without tearing. Uses GDI where that isn't available. | [#381](https://github.com/rust-windowing/softbuffer/pull/381) by Tomás Romero |
| Windows  | With GDI, repaints what Windows discarded, such as after restoring a minimized window. | [#375](https://github.com/rust-windowing/softbuffer/pull/375) by bigtree108-dmytro |
| macOS    | Presents an `IOSurface` without copying it. | [#329](https://github.com/rust-windowing/softbuffer/pull/329) by Mads Marquart, [#389](https://github.com/rust-windowing/softbuffer/pull/389) by thelazylama |
| macOS    | Colors are sRGB instead of the display's own color space. | [DioxusLabs/softbuffer](https://github.com/DioxusLabs/softbuffer/commit/3565549a1a7a8a3b896bba93b3b2f6916e2c9225) by Nico Burns |

The commits keep their authors.

## Platform support

Softbutter supports many platforms, some to a higher degree than others. This is codified with a "tier" system. Tier 1 platforms can be thought of as "tested and guaranteed to work", tier 2 as "will likely work", and tier 3 as "builds in CI".

The tiers are softbuffer's. Softbutter was tested in windows on Wayland, X11 and Windows. **On macOS and
the web it compiles, but nobody has run it yet.** On iOS, Android, Redox, FreeBSD and DRM/KMS it is
untested, and the first four haven't even been compiled.

The current status is as follows (based on the list of platforms exposed by [`raw-window-handle`](https://crates.io/crates/raw-window-handle)):

|  Platform          | Tier | Available |
| ------------------ | ---- | --------- |
| AppKit (macOS)     | 1    | ✅ |
| Wayland            | 1    | ✅ |
| Win32              | 1    | ✅ |
| XCB / Xlib (X11)   | 1    | ✅ |
| Android NDK        | 2    | ✅ |
| UIKit (iOS)        | 2    | ✅ |
| WebAssembly        | 2    | ✅ |
| DRM/KMS            | 3    | ✅ |
| Orbital            | 3    | ✅ |
| GBM/KMS            | N/A  | ❌ |
| Haiku              | N/A  | ❌ |
| OpenHarmony OS NDK | N/A  | ❌ ([#261](https://github.com/rust-windowing/softbuffer/pull/261)) |
| WinRT              | N/A  | ❌ |
| UEFI               | N/A  | ❌ ([#282](https://github.com/rust-windowing/softbuffer/pull/282)) |

Beware that big endian targets are much less tested, and may behave incorrectly.

Pull requests to add support for new platforms are welcome!

## Example

```rust,no_run
use std::num::NonZeroU32;
use std::rc::Rc;

use softbutter::{Context, Pixel, Surface};
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, OwnedDisplayHandle};
use winit::window::{Window, WindowId};

fn main() {
    let event_loop = EventLoop::new().unwrap();
    let context = Context::new(event_loop.owned_display_handle()).unwrap();
    let mut app = App {
        context,
        state: AppState::Initial,
    };
    event_loop.run_app(&mut app).unwrap();
}

#[derive(Debug)]
struct App {
    context: Context<OwnedDisplayHandle>,
    state: AppState,
}

#[derive(Debug)]
enum AppState {
    Initial,
    Suspended {
        window: Rc<Window>,
    },
    Running {
        surface: Surface<OwnedDisplayHandle, Rc<Window>>,
    },
}

impl ApplicationHandler for App {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if let StartCause::Init = cause {
            // Create window on startup.
            let window_attrs = Window::default_attributes();
            let window = event_loop
                .create_window(window_attrs)
                .expect("failed creating window");
            self.state = AppState::Suspended {
                window: Rc::new(window),
            };
        }
    }

    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {
        // Create or re-create the surface.
        let AppState::Suspended { window } = &mut self.state else {
            unreachable!("got resumed event while not suspended");
        };
        let mut surface =
            Surface::new(&self.context, window.clone()).expect("failed creating surface");

        // TODO: https://github.com/rust-windowing/softbuffer/issues/106
        let size = window.inner_size();
        if let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        {
            // Resize surface
            surface.resize(width, height).unwrap();
        }

        self.state = AppState::Running { surface };
    }

    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        // Drop the surface.
        let AppState::Running { surface } = &mut self.state else {
            unreachable!("got resumed event while not running");
        };
        let window = surface.window().clone();
        self.state = AppState::Suspended { window };
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let AppState::Running { surface } = &mut self.state else {
            unreachable!("got window event while suspended");
        };

        if surface.window().id() != window_id {
            return;
        }

        match event {
            WindowEvent::Resized(size) => {
                if let (Some(width), Some(height)) =
                    (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
                {
                    // Resize surface
                    surface.resize(width, height).unwrap();
                }
            }
            WindowEvent::RedrawRequested => {
                // Get the next buffer.
                let mut buffer = surface.next_buffer().unwrap();

                // Render into the buffer.
                for (x, y, pixel) in buffer.pixels_iter() {
                    let red = (x % 255) as u8;
                    let green = (y % 255) as u8;
                    let blue = ((x * y) % 255) as u8;

                    *pixel = Pixel::new_rgb(red, green, blue);
                }

                // Send the buffer to the compositor.
                buffer.present().unwrap();
            }
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            _ => {}
        }
    }
}
```

## Test on WebAssembly

To run an example with the web backend, add the following to `.cargo/config.toml`:
```toml
[target.'cfg(target_family = "wasm")']
runner = "wasm-server-runner"
```

And then run:

```sh
cargo install wasm-server-runner
cargo run --target wasm32-unknown-unknown --example winit
```

And open the link to view the result in the browser.

## Test on Android

To run the Android-specific example on an Android phone:
```sh
cargo apk r --example winit_android
# or
cargo apk r --example winit_multithread_android
```

## MSRV Policy

This crate's Minimum Supported Rust Version (MSRV) is **1.88**, which its latest dependencies need. It
doesn't follow Debian or any other distribution: it goes up when Softbutter or its dependencies need a
newer Rust, along with a minor version bump.

Orbital is not covered by this, as it requires a Rust nightly toolchain to compile.

## Changelog

See the [changelog](CHANGELOG.md) for a list of this package's versions and the changes made in each version.

## Alternatives

[minifb](https://crates.io/crates/minifb) also allows putting a 2D buffer/image on a window in a platform-independent way.
Minifb's approach to doing window management itself, however, is problematic code duplication. We already have very high quality
libraries for this in the Rust ecosystem (such as [winit](https://crates.io/crates/winit)), and minifb's implementation
of window management is not ideal. For example, it occasionally segfaults and is missing key features such as setting
a window icon on some platforms. While adding these features to minifb would be possible, it makes more sense to use
the standard window handling systems instead.

What about [pixels](https://crates.io/crates/pixels)? Pixels accomplishes a very similar goal to Softbutter,
however there are two key differences. Pixels provides some capacity for GPU-accelerated post-processing of what is
displayed, while Softbutter does not. Due to not having this post-processing, Softbutter does not rely on the GPU or
hardware accelerated graphics stack in any way, and is thus more portable to installations that do not have access to
hardware acceleration (e.g. VMs, older computers, computers with misconfigured drivers). Softbutter should be used over
pixels when its GPU-accelerated post-processing effects are not needed.

## License & Credits

This library is dual-licensed under MIT or Apache-2.0, just like minifb and rust. Significant portions of code were taken
from the minifb library to do platform-specific work.

Softbutter is based on softbuffer, by its contributors, under the same licenses.
