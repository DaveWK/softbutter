//! Tests that apply to both kinds of canvas. `web.rs` runs them with a `HtmlCanvasElement` and
//! `web_worker.rs` with an `OffscreenCanvas`.

use std::{num::NonZeroU32, ptr::NonNull};

use js_sys::{Array, Function, Reflect};
use raw_window_handle::{DisplayHandle, RawWindowHandle, WindowHandle};
use softbutter::{AlphaMode, Context, Pixel, Rect, SoftBufferError, Surface};
use wasm_bindgen::JsValue;

pub type WebSurface<'a> = Surface<DisplayHandle<'static>, WindowHandle<'a>>;

pub fn n(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).unwrap()
}

/// A canvas, and how to make a window handle from a pointer to it.
pub struct TestCanvas {
    pub value: JsValue,
    pub handle: fn(NonNull<std::ffi::c_void>) -> RawWindowHandle,
}

impl TestCanvas {
    pub fn surface(&self) -> Result<WebSurface<'_>, SoftBufferError> {
        let handle = (self.handle)(NonNull::from(&self.value).cast());
        // SAFETY: The canvas outlives the borrowed handle and the surface.
        let window = unsafe { WindowHandle::borrow_raw(handle) };
        Surface::new(&Context::new(DisplayHandle::web()).unwrap(), window)
    }

    /// Run JavaScript with the canvas as `canvas`.
    pub fn js(&self, body: &str) -> JsValue {
        Function::new_with_args("canvas", body)
            .call1(&JsValue::NULL, &self.value)
            .unwrap()
    }

    fn size(&self) -> (f64, f64) {
        let get = |name: &str| Reflect::get(&self.value, &name.into()).unwrap();
        (
            get("width").as_f64().unwrap(),
            get("height").as_f64().unwrap(),
        )
    }

    /// The colors that are seen if the canvas is in front of something blue.
    fn over_blue(&self) -> Vec<[u8; 4]> {
        let data = self.js("
            const page = new OffscreenCanvas(canvas.width, canvas.height).getContext('2d');
            page.fillStyle = '#0000ff';
            page.fillRect(0, 0, canvas.width, canvas.height);
            page.drawImage(canvas, 0, 0);
            return Array.from(page.getImageData(0, 0, canvas.width, canvas.height).data);
        ");
        let bytes: Vec<u8> = Array::from(&data)
            .iter()
            .map(|byte| byte.as_f64().unwrap() as u8)
            .collect();
        bytes.as_chunks().0.to_vec()
    }

    /// Whether the browser says that the canvas has an alpha channel. Firefox can't tell that about
    /// an `OffscreenCanvas`.
    fn has_alpha(&self) -> Option<bool> {
        self.js("return canvas.getContext('2d').getContextAttributes?.().alpha")
            .as_bool()
    }
}

const BLUE: [u8; 4] = [0, 0, 255, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const RED: [u8; 4] = [255, 0, 0, 255];

fn present(surface: &mut WebSurface<'_>, pixel: Pixel) {
    let mut buffer = surface.next_buffer().unwrap();
    buffer.pixels().fill(pixel);
    buffer.present().unwrap();
}

#[track_caller]
fn assert_rejected(result: Result<(), SoftBufferError>) {
    assert!(
        matches!(
            result,
            Err(SoftBufferError::UnsupportedAlphaMode {
                alpha_mode: AlphaMode::Postmultiplied
            })
        ),
        "{result:?}"
    );
}

/// An opaque surface hides what is behind it from the start, and can't become transparent. Trying
/// to doesn't disturb it.
pub fn opaque_surface(canvas: TestCanvas) {
    let mut surface = canvas.surface().unwrap();
    assert!(surface.supports_alpha_mode(AlphaMode::Postmultiplied));
    surface.resize(n(3), n(2)).unwrap();
    assert_eq!(surface.alpha_mode(), AlphaMode::Opaque);
    assert_ne!(canvas.has_alpha(), Some(true));
    assert_eq!(canvas.over_blue(), [BLACK; 6]);

    present(&mut surface, Pixel::new_rgb(255, 0, 0));
    assert_eq!(canvas.over_blue(), [RED; 6]);

    assert!(surface.supports_alpha_mode(AlphaMode::Opaque));
    assert!(!surface.supports_alpha_mode(AlphaMode::Postmultiplied));
    assert_rejected(surface.configure(n(3), n(2), AlphaMode::Postmultiplied));
    assert_rejected(surface.configure(n(5), n(4), AlphaMode::Postmultiplied));
    assert_eq!(surface.alpha_mode(), AlphaMode::Opaque);
    assert_eq!(canvas.size(), (3., 2.));
    assert_eq!(canvas.over_blue(), [RED; 6]);
    assert_eq!(surface.next_buffer().unwrap().age(), 1);

    surface.resize(n(2), n(2)).unwrap();
    assert_eq!(canvas.over_blue(), [BLACK; 4]);
}

/// A surface that started out transparent can switch in both directions.
pub fn transparent_surface(canvas: TestCanvas) {
    let mut surface = canvas.surface().unwrap();
    surface
        .configure(n(2), n(1), AlphaMode::Postmultiplied)
        .unwrap();
    assert_ne!(canvas.has_alpha(), Some(false));
    assert_eq!(canvas.over_blue(), [BLUE; 2]);
    present(&mut surface, Pixel::new_rgba(255, 0, 0, 0));
    assert_eq!(canvas.over_blue(), [BLUE; 2]);

    // Nothing of the transparent frame may stay visible, even if only a part is presented.
    surface.configure(n(2), n(1), AlphaMode::Opaque).unwrap();
    assert_eq!(canvas.over_blue(), [BLACK; 2]);
    let mut buffer = surface.next_buffer().unwrap();
    assert_eq!(buffer.age(), 0);
    buffer.pixels().fill(Pixel::new_rgb(255, 0, 0));
    let left = Rect {
        x: 0,
        y: 0,
        width: n(1),
        height: n(1),
    };
    buffer.present_with_damage(&[left]).unwrap();
    assert_eq!(canvas.over_blue(), [RED, BLACK]);
    surface.resize(n(3), n(1)).unwrap();
    assert_eq!(canvas.over_blue(), [BLACK; 3]);
    // Configuring the same again keeps the frame and its history.
    present(&mut surface, Pixel::new_rgb(255, 0, 0));
    surface.resize(n(3), n(1)).unwrap();
    assert_eq!(canvas.over_blue(), [RED; 3]);
    assert_eq!(surface.next_buffer().unwrap().age(), 1);

    assert!(surface.supports_alpha_mode(AlphaMode::Postmultiplied));
    surface
        .configure(n(3), n(1), AlphaMode::Postmultiplied)
        .unwrap();
    assert_eq!(surface.next_buffer().unwrap().age(), 0);
    present(&mut surface, Pixel::new_rgba(255, 0, 0, 0));
    assert_eq!(canvas.over_blue(), [BLUE; 3]);
}

/// The options of a context that the application created can't be changed anymore.
pub fn existing_context(new_canvas: fn() -> TestCanvas) {
    for size in ["", "canvas.width = 0; canvas.height = 0;"] {
        let canvas = new_canvas();
        // The transformation must not move what the backend draws.
        canvas.js(&format!(
            "canvas.getContext('2d').translate(50, 50); {size}"
        ));
        let mut surface = canvas.surface().unwrap();
        surface.resize(n(2), n(2)).unwrap();
        assert_eq!(canvas.over_blue(), [BLACK; 4]);
        surface
            .configure(n(2), n(2), AlphaMode::Postmultiplied)
            .unwrap();
        present(&mut surface, Pixel::new_rgba(255, 0, 0, 0));
        assert_eq!(canvas.over_blue(), [BLUE; 4]);

        let canvas = new_canvas();
        canvas.js(&format!(
            "canvas.getContext('2d', {{alpha: false}}); {size}"
        ));
        let mut surface = canvas.surface().unwrap();
        assert_rejected(surface.configure(n(2), n(2), AlphaMode::Postmultiplied));
        assert!(!surface.supports_alpha_mode(AlphaMode::Postmultiplied));
        surface.resize(n(2), n(2)).unwrap();
        present(&mut surface, Pixel::new_rgb(255, 0, 0));
        assert_eq!(canvas.over_blue(), [RED; 4]);
    }
}

/// The error of creating and configuring a surface, whichever of the two fails.
pub fn setup_error(canvas: &TestCanvas) -> String {
    canvas
        .surface()
        .and_then(|mut surface| surface.resize(n(2), n(2)))
        .unwrap_err()
        .to_string()
}

pub fn other_context_type(canvas: TestCanvas) {
    canvas.js("canvas.getContext('bitmaprenderer')");
    let error = setup_error(&canvas);
    assert!(error.contains("was already created"), "{error}");
}

/// Only a canvas with foreign content is reported as such.
pub fn fetch_errors(canvas: TestCanvas) {
    let mut surface = canvas.surface().unwrap();
    surface.resize(n(2), n(2)).unwrap();
    let mut fail_with = |error: &str| {
        canvas.js(&format!(
            "canvas.getContext('2d').getImageData = () => {{ throw {error}; }}"
        ));
        surface.fetch().unwrap_err().to_string()
    };

    let error = fail_with("new DOMException('Tainted.', 'SecurityError')");
    assert!(error.contains("different origin"), "{error}");
    for (error, cause) in [
        ("new RangeError('No memory.')", "RangeError: No memory."),
        (
            "new DOMException('Too large.', 'IndexSizeError')",
            "IndexSizeError: Too large.",
        ),
        ("'text'", "text"),
    ] {
        let error = fail_with(error);
        assert!(error.contains(cause), "{error}");
        assert!(!error.contains("different origin"), "{error}");
    }
}

/// The page may change the size of the canvas at any time.
pub fn fetch_after_the_page_resized_the_canvas(canvas: TestCanvas) {
    let mut surface = canvas.surface().unwrap();
    surface
        .configure(n(2), n(2), AlphaMode::Postmultiplied)
        .unwrap();
    present(&mut surface, Pixel::new_rgb(255, 0, 0));
    canvas.js("canvas.width = 0;");
    assert_eq!(surface.fetch().unwrap(), [Pixel::new_rgba(0, 0, 0, 0); 4]);
}

/// Firefox can't read such a wide canvas, which has nothing to do with its origin.
pub fn fetch_wide_canvas(canvas: TestCanvas) {
    let mut surface = canvas.surface().unwrap();
    surface.resize(n(70_000), n(1)).unwrap();
    match surface.fetch() {
        Ok(pixels) => assert_eq!(pixels.len(), 70_000),
        Err(error) => assert!(!error.to_string().contains("different origin"), "{error}"),
    }
}
