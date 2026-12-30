//! Run each ignored test separately on a disposable virtual display.
#![cfg(all(target_os = "linux", any(feature = "wayland", feature = "x11")))]

use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use softbutter::{AlphaMode, Pixel, Rect, Surface};
use std::num::NonZeroU32;

fn n(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).unwrap()
}

fn exercise(surface: &mut Surface<impl HasDisplayHandle, impl HasWindowHandle>) {
    surface.configure(n(3), n(2), AlphaMode::Ignored).unwrap();
    let mut buffer = surface.next_buffer().unwrap();
    let expected = [(0, 0), (1, 0), (2, 0), (0, 1), (1, 1), (2, 1)];
    assert!(buffer.pixels_iter().map(|(x, y, _)| (x, y)).eq(expected));
    assert!(buffer
        .pixels_iter()
        .rev()
        .map(|(x, y, _)| (x, y))
        .eq(expected.into_iter().rev()));
    buffer.pixels().fill(Pixel::default());
    buffer.present().unwrap();
    surface.configure(n(3), n(2), AlphaMode::Opaque).unwrap();
    let mut buffer = surface.next_buffer().unwrap();
    assert_eq!(buffer.age(), 0);
    buffer.pixels().fill(Pixel::new_rgb(1, 2, 3));
    let full = Rect {
        x: 0,
        y: 0,
        width: NonZeroU32::MAX,
        height: NonZeroU32::MAX,
    };
    buffer
        .present_with_damage(&[full, Rect { x: 3, ..full }])
        .unwrap();
    {
        let mut discarded = surface.next_buffer().unwrap();
        discarded.pixels()[0] = Pixel::new_rgb(5, 6, 7);
    }
    let mut buffer = surface.next_buffer().unwrap();
    assert_eq!(buffer.age(), 0);
    buffer.pixels().fill(Pixel::new_rgb(1, 2, 3));
    buffer
        .present_with_damage(&[Rect { y: 2, ..full }])
        .unwrap();
}

#[cfg(feature = "wayland")]
#[test]
#[ignore = "requires an isolated Wayland compositor"]
fn wayland() {
    use winit::platform::wayland::EventLoopBuilderExtWayland;
    let event_loop = winit::event_loop::EventLoop::builder()
        .with_wayland()
        .with_any_thread(true)
        .build()
        .unwrap();
    #[allow(deprecated)]
    let window = event_loop
        .create_window(winit::window::Window::default_attributes())
        .unwrap();
    let context = softbutter::Context::new(&window).unwrap();
    let mut surface = Surface::new(&context, &window).unwrap();
    exercise(&mut surface);
}

#[cfg(feature = "x11")]
#[test]
#[ignore = "requires an isolated 24-bit X server"]
fn x11() {
    use raw_window_handle::{
        DisplayHandle, RawDisplayHandle, RawWindowHandle, WindowHandle, XcbDisplayHandle,
        XcbWindowHandle,
    };
    use softbutter::{Context, Surface};
    use std::time::{Duration, Instant};
    use x11rb::{
        connection::Connection,
        protocol::xproto::{self, ConnectionExt as _},
        xcb_ffi::XCBConnection,
    };

    let (conn, screen) = XCBConnection::connect(None).expect("Failed to connect to X server");

    // Force a private connection so the observer cannot flush the presenter.
    let display_handle = XcbDisplayHandle::new(None, screen as _);

    // Create a new window.
    let width = 64u16;
    let height = 64u16;

    let window = conn.generate_id().unwrap();
    let screen = &conn.setup().roots[screen];
    let (root_visual, root_parent) = (screen.root_visual, screen.root);
    conn.create_window(
        x11rb::COPY_FROM_PARENT as _,
        window,
        root_parent,
        0,
        0,
        width,
        height,
        0,
        xproto::WindowClass::COPY_FROM_PARENT,
        root_visual,
        &xproto::CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(screen.white_pixel)
            .event_mask(xproto::EventMask::EXPOSURE | xproto::EventMask::STRUCTURE_NOTIFY),
    )
    .unwrap()
    .check()
    .unwrap();

    let mut window_handle = XcbWindowHandle::new(NonZeroU32::new(window).unwrap());
    window_handle.visual_id = NonZeroU32::new(root_visual);

    // Create a new softbutter context.
    // SAFETY: The display and window handles outlive the context.
    let display_handle =
        unsafe { DisplayHandle::borrow_raw(RawDisplayHandle::Xcb(display_handle)) };
    let window_handle = unsafe { WindowHandle::borrow_raw(RawWindowHandle::Xcb(window_handle)) };
    let context = Context::new(display_handle).unwrap();
    let mut surface = Surface::new(&context, window_handle).unwrap();
    conn.map_window(window).unwrap().check().unwrap();
    surface
        .resize(64.try_into().unwrap(), 64.try_into().unwrap())
        .unwrap();
    let mut buffer = surface.next_buffer().unwrap();
    buffer.pixels().fill(Pixel::new_rgb(10, 20, 30));
    buffer.present().unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let reply = conn
            .get_image(xproto::ImageFormat::Z_PIXMAP, window, 0, 0, 1, 1, u32::MAX)
            .unwrap()
            .reply()
            .unwrap();
        if reply.data[..3] == [30, 20, 10] {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "frame still missing: {:?}",
            reply.data
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    // Larger than a typical 16 MiB BIG-REQUESTS limit on the wire path.
    if std::env::var_os("SOFTBUTTER_TEST_WIRE").is_some() {
        use x11rb::connection::RequestConnection;
        assert!(conn.extension_information("MIT-SHM").unwrap().is_none());
        surface.resize(n(4096), n(1100)).unwrap();
        let mut buffer = surface.next_buffer().unwrap();
        buffer.pixels().fill(Pixel::new_rgb(4, 5, 6));
        buffer.present().unwrap();
    }
    exercise(&mut surface);
    for width in [16383, 16384, 16385] {
        surface.resize(n(width), n(2)).unwrap();
        let mut buffer = surface.next_buffer().unwrap();
        assert_eq!(buffer.byte_stride().get(), width * 4);
        assert_eq!(buffer.pixels().len(), width as usize * 2);
    }
}
