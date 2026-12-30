//! Exercise OffscreenCanvas in an environment without a Window or Document.
#![cfg(target_arch = "wasm32")]

use raw_window_handle::WebOffscreenCanvasWindowHandle;
use softbutter::Pixel;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

mod web_common;
use web_common::TestCanvas;

wasm_bindgen_test_configure!(run_in_dedicated_worker);

fn canvas() -> TestCanvas {
    TestCanvas {
        value: web_sys::OffscreenCanvas::new(2, 2).unwrap().into(),
        handle: |canvas| WebOffscreenCanvasWindowHandle::new(canvas).into(),
    }
}

#[wasm_bindgen_test]
fn offscreen_canvas_without_document() {
    assert!(web_sys::window().is_none());
    let canvas = canvas();
    let mut surface = canvas.surface().unwrap();
    let size = 2.try_into().unwrap();
    surface.resize(size, size).unwrap();
    let mut buffer = surface.next_buffer().unwrap();
    let color = Pixel::new_rgb(12, 34, 56);
    buffer.pixels().fill(color);
    buffer.present().unwrap();
    assert_eq!(surface.fetch().unwrap(), [color; 4]);
}

#[wasm_bindgen_test]
fn opaque_surface() {
    web_common::opaque_surface(canvas());
}

#[wasm_bindgen_test]
fn transparent_surface() {
    web_common::transparent_surface(canvas());
}

#[wasm_bindgen_test]
fn existing_context() {
    web_common::existing_context(canvas);
}

#[wasm_bindgen_test]
fn other_context_type() {
    web_common::other_context_type(canvas());
}

#[wasm_bindgen_test]
fn transferred_canvas() {
    let canvas = canvas();
    canvas.js("structuredClone(canvas, {transfer: [canvas]})");
    let error = web_common::setup_error(&canvas);
    assert!(error.contains("was transferred"), "{error}");
}

#[wasm_bindgen_test]
fn fetch_errors() {
    web_common::fetch_errors(canvas());
}

#[wasm_bindgen_test]
fn fetch_after_the_page_resized_the_canvas() {
    web_common::fetch_after_the_page_resized_the_canvas(canvas());
}

#[wasm_bindgen_test]
fn fetch_wide_canvas() {
    web_common::fetch_wide_canvas(canvas());
}
