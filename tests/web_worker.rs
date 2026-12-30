//! Exercise OffscreenCanvas in an environment without a Window or Document.
#![cfg(target_arch = "wasm32")]

use std::ptr::NonNull;

use raw_window_handle::{DisplayHandle, WebOffscreenCanvasWindowHandle, WindowHandle};
use softbutter::{Context, Pixel, Surface};
use wasm_bindgen::JsValue;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_dedicated_worker);

#[wasm_bindgen_test]
fn offscreen_canvas_without_document() {
    assert!(web_sys::window().is_none());
    let canvas = web_sys::OffscreenCanvas::new(2, 2).unwrap();
    let value: &JsValue = canvas.as_ref();
    let handle = WebOffscreenCanvasWindowHandle::new(NonNull::from(value).cast());
    // SAFETY: The canvas and its JsValue outlive the borrowed handle and surface.
    let window = unsafe { WindowHandle::borrow_raw(handle.into()) };
    let context = Context::new(DisplayHandle::web()).unwrap();
    let mut surface = Surface::new(&context, window).unwrap();
    let size = 2.try_into().unwrap();
    surface.resize(size, size).unwrap();
    let mut buffer = surface.next_buffer().unwrap();
    let color = Pixel::new_rgb(12, 34, 56);
    buffer.pixels().fill(color);
    buffer.present().unwrap();
    assert_eq!(surface.fetch().unwrap(), [color; 4]);
}
