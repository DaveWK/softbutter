//! Canvas integration tests. The worker runs in a separate test binary.
#![cfg(target_arch = "wasm32")]

use std::{num::NonZeroU32, ptr::NonNull};

use raw_window_handle::{DisplayHandle, WebCanvasWindowHandle, WindowHandle};
use softbutter::{AlphaMode, Context, Pixel, Rect, Surface};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

fn n(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).unwrap()
}

fn with_canvas(test: impl FnOnce(&mut Surface<DisplayHandle<'static>, WindowHandle<'_>>)) {
    let canvas: web_sys::HtmlCanvasElement = web_sys::window()
        .unwrap()
        .document()
        .unwrap()
        .create_element("canvas")
        .unwrap()
        .dyn_into()
        .unwrap();
    let value: &JsValue = canvas.as_ref();
    let handle = WebCanvasWindowHandle::new(NonNull::from(value).cast());
    // SAFETY: The canvas and its JsValue outlive the borrowed handle and surface.
    let window = unsafe { WindowHandle::borrow_raw(handle.into()) };
    let context = Context::new(DisplayHandle::web()).unwrap();
    let mut surface = Surface::new(&context, window).unwrap();
    surface
        .configure(n(3), n(2), AlphaMode::Postmultiplied)
        .unwrap();
    test(&mut surface);
}

#[wasm_bindgen_test]
fn fetch_preserves_alpha() {
    with_canvas(|surface| {
        // Choose colors that round-trip through premultiplied canvas storage.
        let pixels = [
            Pixel::new_rgb(1, 2, 3),
            Pixel::new_rgba(255, 0, 0, 128),
            Pixel::new_rgba(0, 0, 0, 0),
        ];
        let mut buffer = surface.next_buffer().unwrap();
        for row in buffer.pixel_rows() {
            row[..3].copy_from_slice(&pixels);
        }
        buffer.present().unwrap();
        assert_eq!(surface.fetch().unwrap(), pixels.repeat(2));
    });
}

#[wasm_bindgen_test]
fn damage_is_clipped_to_the_canvas() {
    with_canvas(|surface| {
        let red = Pixel::new_rgb(255, 0, 0);
        let blue = Pixel::new_rgb(0, 0, 255);
        let mut buffer = surface.next_buffer().unwrap();
        buffer.pixels().fill(red);
        buffer.present().unwrap();

        let outside = Rect {
            x: 3,
            y: 0,
            width: NonZeroU32::MAX,
            height: NonZeroU32::MAX,
        };
        let corner = Rect {
            x: 2,
            y: 1,
            ..outside
        };
        let mut buffer = surface.next_buffer().unwrap();
        buffer.pixels().fill(blue);
        buffer.present_with_damage(&[corner, outside]).unwrap();
        let mut expected = [red; 6];
        expected[5] = blue;
        assert_eq!(surface.fetch().unwrap(), expected);

        for damage in [&[outside][..], &[]] {
            let mut buffer = surface.next_buffer().unwrap();
            buffer.pixels().fill(blue);
            buffer.present_with_damage(damage).unwrap();
            assert_eq!(surface.fetch().unwrap(), expected);
        }
    });
}

#[wasm_bindgen_test]
fn abandoning_a_frame_and_resizing_invalidate_history() {
    with_canvas(|surface| {
        let color = Pixel::new_rgb(1, 2, 3);
        let mut buffer = surface.next_buffer().unwrap();
        buffer.pixels().fill(color);
        buffer.present().unwrap();
        {
            let mut discarded = surface.next_buffer().unwrap();
            assert_eq!(discarded.age(), 1);
            discarded.pixels()[0] = Pixel::new_rgb(4, 5, 6);
        }
        assert_eq!(surface.fetch().unwrap(), [color; 6]);
        let mut buffer = surface.next_buffer().unwrap();
        assert_eq!(buffer.age(), 0);
        buffer.pixels().fill(color);
        buffer.present().unwrap();

        surface.resize(n(5), n(3)).unwrap();
        let mut buffer = surface.next_buffer().unwrap();
        assert_eq!(buffer.age(), 0);
        let resized = Pixel::new_rgb(4, 5, 6);
        buffer.pixels().fill(resized);
        buffer.present().unwrap();
        assert_eq!(surface.fetch().unwrap(), [resized; 15]);
    });
}

/// The upload from shared memory is only tested if the memory really is shared.
#[cfg(target_feature = "atomics")]
#[wasm_bindgen_test]
fn memory_is_shared() {
    let memory: js_sys::WebAssembly::Memory = wasm_bindgen::memory().unchecked_into();
    assert!(memory
        .buffer()
        .is_instance_of::<js_sys::SharedArrayBuffer>());
}
