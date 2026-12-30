# Softbutter

**I Can't Believe It's Not SoftBuffer!**

Render an image on the CPU and show it on a window in a cross-platform manner.

There exist many libraries for doing realtime rendering on the GPU, such as `wgpu`, `blade`,
`ash`, etc. This is often the sensible choice, but there are a few cases where it makes sense to
render on the CPU, such as for learning purposes, drawing simple 2D scenes or GUIs, or as a
fallback rendering path when a GPU isn't available. Softbutter allows you to do this.

Softbutter is a fork of [softbuffer](https://github.com/rust-windowing/softbuffer), which its
maintainers at `rust-windowing` wrote and still develop. It starts from their `master` branch after
0.4.8 and adds fixes that aren't in a softbuffer release. [What's different](#whats-different-from-softbuffer)
lists the main ones. It isn't a drop-in replacement for softbuffer 0.4: the API is that of
softbuffer's `master` branch, which has breaking changes. See the
[changelog](https://github.com/DaveWK/softbutter/blob/main/CHANGELOG.md).

Please report problems with Softbutter [here](https://github.com/DaveWK/softbutter/issues) and not to
softbuffer.

## Installation

Softbutter isn't on crates.io. Add it from this repository:

```toml
[dependencies]
softbutter = { git = "https://github.com/DaveWK/softbutter", tag = "v0.5.0" }
```

These features choose the backends on Linux, FreeBSD and NetBSD. The other platforms need none.

| Feature | Default | Backend |
| ------- | ------- | ------- |
| `wayland` | Yes | Wayland |
| `wayland-dlopen` | Yes | Loads the Wayland libraries at runtime instead of linking to them |
| `x11` | Yes | X11 |
| `x11-dlopen` | Yes | Loads the X11 libraries at runtime instead of linking to them |
| `kms` | No | DRM/KMS, for drawing without a window system |

## Usage

To use Softbutter, first create a window using `winit`, `sdl3`, or any other crate that provides a
[`raw_window_handle::HasWindowHandle`](https://docs.rs/raw-window-handle/0.6.2/raw_window_handle/trait.HasWindowHandle.html).

Create a `Context` and `Surface`, then call `Surface::resize` or `Surface::configure` with the nonzero
physical size of the window. Repeat when the size changes. Call `Surface::next_buffer()` to get a
`Buffer` that you can draw into. Once you're done drawing, call `Buffer::present()` to show the buffer
on the window. There is an [example](#example) below.

UEFI has no windows, and `raw-window-handle` has no type for its screens. There, create the surface
with `Surface::from_uefi_graphics_output`, which takes a pointer to the firmware's Graphics Output
Protocol and needs no `Context`. The rest is the same. See the
[UEFI example](https://github.com/DaveWK/softbutter/tree/main/examples/uefi).

Note that Softbutter only provides the `&mut [...]` buffer, it does not provide any rendering
primitives for drawing rectangles, circles, curves and so on. For that, you'll want to use crates
like [`tiny-skia`](https://docs.rs/tiny-skia/) or [`vello_cpu`](https://docs.rs/vello_cpu/).

## How it works

Most platforms have a compositor of some sort (WindowServer on macOS, Desktop Window Manager on
Windows, the Wayland compositor, etc). This is a separate process that applications communicate
with over IPC, and it is responsible for taking the various surfaces that applications send to it
and mash ("composite") them together in the right way to render the user's desktop on the
connected monitors.

The role of Softbutter then is to create a shared memory region (i.e. `Buffer`) that can be
written to from the CPU, and then handed to the compositor (in `Buffer::present`). Softbutter
keeps a set of buffers around per surface to implement double-buffering (depending on platform
requirements).

Softbutter strives to present buffers in a zero-copy manner. One interesting wrinkle here is that
the compositor is often GPU-accelerated, so on platforms without a unified memory architecture,
some copying is inherently necessary (though when possible, it is done in hardware using DMA).

## What's different from softbuffer

These are the main changes. The [changelog](https://github.com/DaveWK/softbutter/blob/main/CHANGELOG.md)
has all of them.

| Platform | Change | From |
| -------- | ------ | ---- |
| All      | A buffer's age is unknown again after a frame that was abandoned or not presented. | Softbutter |
| Wayland  | A window that is covered no longer blocks the program's other windows. | Softbutter |
| Wayland  | Rows with padding fit in the shared memory in debug builds. | Softbutter |
| Wayland  | Returns an error when the shared memory can't grow, instead of writing out of bounds. | [#387](https://github.com/rust-windowing/softbuffer/pull/387) by huangrui |
| X11      | Frames are sent at once instead of when something else is, and frames too large for one request are split. | Softbutter |
| Windows  | Presents whole frames through a DXGI swap chain, without tearing. Uses GDI where that isn't available. | [#381](https://github.com/rust-windowing/softbuffer/pull/381) by Tomás Romero |
| Windows  | With GDI, repaints what Windows discarded, such as after restoring a minimized window. | [#375](https://github.com/rust-windowing/softbuffer/pull/375) by bigtree108-dmytro |
| macOS    | Presents an `IOSurface` without copying it. | [#329](https://github.com/rust-windowing/softbuffer/pull/329) by Mads Marquart, [#389](https://github.com/rust-windowing/softbuffer/pull/389) by thelazylama |
| macOS    | Colors are sRGB instead of the display's own color space. | [DioxusLabs/softbuffer](https://github.com/DioxusLabs/softbuffer/commit/3565549a1a7a8a3b896bba93b3b2f6916e2c9225) by Nico Burns |
| Web      | Reading the window back keeps the transparency of its pixels. | Softbutter |
| Android  | A frame that was abandoned isn't shown. | Softbutter |
| UEFI     | Draws on the firmware's screen, before an operating system is started. | Softbutter |
| DRM/KMS  | Follows the row length that the driver chose, and releases framebuffers that are no longer shown. | Softbutter |

The commits keep their authors.

## Platform support

"Tested" means that Softbutter was run there and what it drew was checked. "Compiles" means just that:
nobody has run it there yet, **including on macOS**.

| Platform           | Status |
| ------------------ | ------ |
| Wayland            | Tested on Linux, compiles on FreeBSD and NetBSD |
| XCB / Xlib (X11)   | Tested on Linux, compiles on FreeBSD and NetBSD |
| Win32              | Tested |
| WebAssembly        | Tested in Firefox and Chrome |
| UEFI               | Tested in QEMU on x86-64, but not on real firmware. Compiles on i686 and AArch64 |
| AppKit (macOS)     | Compiles |
| UIKit (iOS)        | Compiles |
| Android NDK        | Compiles |
| DRM/KMS            | Compiles |
| Orbital            | Compiles |
| GBM/KMS            | Not supported |
| Haiku              | Not supported |
| OpenHarmony OS NDK | Not supported ([softbuffer #261](https://github.com/rust-windowing/softbuffer/pull/261)) |
| WinRT              | Not supported |

Beware that big endian targets are much less tested, and may behave incorrectly.

Pull requests to add support for new platforms are welcome!
[CONTRIBUTING.md](https://github.com/DaveWK/softbutter/blob/main/CONTRIBUTING.md) explains how to run the
tests, also in browsers and on Android.

## Example

```rust,no_run
use std::num::NonZeroU32;
use std::rc::Rc;

use softbutter::{Context, Pixel, Surface};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop, OwnedDisplayHandle};
use winit::window::{Window, WindowId};

fn main() {
    let event_loop = EventLoop::new().unwrap();
    let context = Context::new(event_loop.owned_display_handle()).unwrap();
    let mut app = App {
        context,
        window: None,
        surface: None,
    };
    event_loop.run_app(&mut app).unwrap();
}

#[derive(Debug)]
struct App {
    context: Context<OwnedDisplayHandle>,
    window: Option<Rc<Window>>,
    surface: Option<Surface<OwnedDisplayHandle, Rc<Window>>>,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window = self.window.get_or_insert_with(|| {
            Rc::new(event_loop.create_window(Window::default_attributes()).unwrap())
        });
        self.surface.get_or_insert_with(|| Surface::new(&self.context, window.clone()).unwrap());
        window.request_redraw();
    }

    fn suspended(&mut self, _: &ActiveEventLoop) {
        self.surface = None;
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(window) = &self.window else { return };
        if window.id() != window_id {
            return;
        }

        match event {
            WindowEvent::Resized(_) => window.request_redraw(),
            WindowEvent::RedrawRequested => {
                let Some(surface) = &mut self.surface else { return };
                let size = window.inner_size();
                let (Some(width), Some(height)) =
                    (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
                else {
                    return;
                };
                surface.resize(width, height).unwrap();
                let mut buffer = surface.next_buffer().unwrap();

                // Only the first width pixels in each row are visible.
                for (y, row) in buffer.pixel_rows().enumerate() {
                    for (x, pixel) in row[..width.get() as usize].iter_mut().enumerate() {
                        *pixel = Pixel::new_rgb(x as u8, y as u8, (x ^ y) as u8);
                    }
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

## MSRV Policy

This crate's Minimum Supported Rust Version (MSRV) is **1.88**, which its latest dependencies need. It
doesn't follow Debian or any other distribution: it goes up when Softbutter or its dependencies need a
newer Rust, along with a minor version bump.

Orbital is not covered by this, as it requires a Rust nightly toolchain to compile.

## Changelog

See the [changelog](https://github.com/DaveWK/softbutter/blob/main/CHANGELOG.md) for a list of this package's versions and the changes made in each version.

## Alternatives

[minifb](https://crates.io/crates/minifb) also allows putting a 2D buffer/image on a window in a platform-independent way.
Minifb's approach to doing window management itself, however, is problematic code duplication. We already have very high quality
libraries for this in the Rust ecosystem (such as [winit](https://crates.io/crates/winit)), and minifb's implementation
of window management offers less than they do. It makes more sense to use the standard window handling systems instead.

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
