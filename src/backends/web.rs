//! Implementation of software buffering for web targets.

#![allow(clippy::uninlined_format_args)]

use js_sys::{Object, Reflect};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::ImageData;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};
use web_sys::{OffscreenCanvas, OffscreenCanvasRenderingContext2d};

use crate::backend_interface::*;
use crate::error::{InitError, SwResultExt};
use crate::{util, AlphaMode, Pixel, Rect, SoftBufferError};
use std::fmt;
use std::marker::PhantomData;
use std::num::NonZeroU32;

/// Display implementation for the web platform.
#[derive(Clone, Debug)]
pub struct WebDisplayImpl<D> {
    _display: D,
}

impl<D: HasDisplayHandle> ContextInterface<D> for WebDisplayImpl<D> {
    fn new(display: D) -> Result<Self, InitError<D>> {
        let raw = display.display_handle()?.as_raw();
        let RawDisplayHandle::Web(..) = raw else {
            return Err(InitError::Unsupported(display));
        };

        Ok(Self { _display: display })
    }
}

#[derive(Debug)]
pub struct WebImpl<D, W> {
    /// The handle and context to the canvas that we're drawing to.
    canvas: Canvas,

    /// The buffer that we're drawing to.
    buffer: util::PixelBuffer,
    #[cfg(target_feature = "atomics")]
    upload: Option<js_sys::Uint8ClampedArray>,

    /// Buffer has been presented.
    buffer_presented: bool,

    /// The current canvas width/height.
    size: Option<(NonZeroU32, NonZeroU32)>,

    /// The underlying window handle.
    window_handle: W,

    /// The underlying display handle.
    _display: PhantomData<D>,
}

/// Holding canvas and context for [`HtmlCanvasElement`] or [`OffscreenCanvas`],
/// since they have different types.
#[derive(Debug)]
enum Canvas {
    Canvas {
        canvas: HtmlCanvasElement,
        ctx: CanvasRenderingContext2d,
    },
    OffscreenCanvas {
        canvas: OffscreenCanvas,
        ctx: OffscreenCanvasRenderingContext2d,
    },
}

impl<D: HasDisplayHandle, W: HasWindowHandle> WebImpl<D, W> {
    fn from_canvas(canvas: HtmlCanvasElement, window: W) -> Result<Self, SoftBufferError> {
        let ctx = Self::resolve_ctx(canvas.get_context("2d").ok(), "CanvasRenderingContext2d")?;

        Ok(Self {
            canvas: Canvas::Canvas { canvas, ctx },
            buffer: util::PixelBuffer(Vec::new()),
            #[cfg(target_feature = "atomics")]
            upload: None,
            buffer_presented: false,
            size: None,
            window_handle: window,
            _display: PhantomData,
        })
    }

    fn from_offscreen_canvas(canvas: OffscreenCanvas, window: W) -> Result<Self, SoftBufferError> {
        let ctx = Self::resolve_ctx(
            canvas.get_context("2d").ok(),
            "OffscreenCanvasRenderingContext2d",
        )?;

        Ok(Self {
            canvas: Canvas::OffscreenCanvas { canvas, ctx },
            buffer: util::PixelBuffer(Vec::new()),
            #[cfg(target_feature = "atomics")]
            upload: None,
            buffer_presented: false,
            size: None,
            window_handle: window,
            _display: PhantomData,
        })
    }

    fn resolve_ctx<T: JsCast>(
        result: Option<Option<Object>>,
        name: &str,
    ) -> Result<T, SoftBufferError> {
        let ctx = result
            .swbuf_err("Canvas already controlled using `OffscreenCanvas`")?
            .swbuf_err(format!(
                "A canvas context other than `{name}` was already created"
            ))?
            .dyn_into()
            .unwrap_or_else(|_| panic!("`getContext(\"2d\") didn't return a `{name}`"));

        Ok(ctx)
    }
}

impl<D: HasDisplayHandle, W: HasWindowHandle> SurfaceInterface<D, W> for WebImpl<D, W> {
    type Context = WebDisplayImpl<D>;
    type Buffer<'surface>
        = BufferImpl<'surface>
    where
        Self: 'surface;

    fn new(window: W, _display: &WebDisplayImpl<D>) -> Result<Self, InitError<W>> {
        let raw = window.window_handle()?.as_raw();
        let canvas: HtmlCanvasElement = match raw {
            RawWindowHandle::Web(handle) => {
                web_sys::window()
                    .and_then(|window| window.document())
                    .swbuf_err("Canvas lookup by ID requires a document")?
                    .query_selector(&format!("canvas[data-raw-handle=\"{}\"]", handle.id))
                    // `querySelector` only throws an error if the selector is invalid.
                    .unwrap()
                    .swbuf_err("No canvas found with the given id")?
                    // We already made sure this was a canvas in `querySelector`.
                    .unchecked_into()
            }
            RawWindowHandle::WebCanvas(handle) => {
                let value: &JsValue = unsafe { handle.obj.cast().as_ref() };
                value.clone().unchecked_into()
            }
            RawWindowHandle::WebOffscreenCanvas(handle) => {
                let value: &JsValue = unsafe { handle.obj.cast().as_ref() };
                let canvas: OffscreenCanvas = value.clone().unchecked_into();

                return Self::from_offscreen_canvas(canvas, window).map_err(InitError::Failure);
            }
            _ => return Err(InitError::Unsupported(window)),
        };

        Self::from_canvas(canvas, window).map_err(InitError::Failure)
    }

    /// Get the inner window handle.
    #[inline]
    fn window(&self) -> &W {
        &self.window_handle
    }

    #[inline]
    fn supports_alpha_mode(&self, alpha_mode: AlphaMode) -> bool {
        matches!(alpha_mode, AlphaMode::Opaque | AlphaMode::Postmultiplied)
    }

    /// De-duplicates the error handling between `HtmlCanvasElement` and `OffscreenCanvas`.
    /// Resize the canvas to the given dimensions.
    fn configure(
        &mut self,
        width: NonZeroU32,
        height: NonZeroU32,
        _alpha_mode: AlphaMode,
    ) -> Result<(), SoftBufferError> {
        if self.size != Some((width, height)) {
            let len = width.get() as usize * height.get() as usize;
            self.buffer
                .0
                .try_reserve(len.saturating_sub(self.buffer.len()))
                .swbuf_err("Failed to allocate canvas pixels")?;
            self.buffer.resize(len, Pixel::INIT);
            self.buffer_presented = false;
            #[cfg(target_feature = "atomics")]
            {
                self.upload = None;
            }
            self.canvas.set_width(width.get());
            self.canvas.set_height(height.get());
            self.size = Some((width, height));
        }

        // TODO: Re-resolve the canvas context with `alpha` value.

        Ok(())
    }

    fn next_buffer(&mut self, _alpha_mode: AlphaMode) -> Result<BufferImpl<'_>, SoftBufferError> {
        Ok(BufferImpl {
            canvas: &self.canvas,
            buffer: &mut self.buffer,
            #[cfg(target_feature = "atomics")]
            upload: &mut self.upload,
            buffer_presented: &mut self.buffer_presented,
            size: self.size,
        })
    }

    fn fetch(&mut self) -> Result<Vec<Pixel>, SoftBufferError> {
        let (width, height) = self
            .size
            .expect("Must set size of surface before calling `fetch()`");

        // The size of the canvas doesn't matter, pixels outside of it are transparent.
        let image_data = self
            .canvas
            .get_image_data(0., 0., width.get().into(), height.get().into())
            .map_err(|error| {
                let message = match JsError::new(&error) {
                    JsError { name, .. } if name == "SecurityError" => {
                        "`Canvas` contains pixels from a different origin".to_string()
                    }
                    // The size is too large for the browser, or there isn't enough memory.
                    error => format!("Failed to read {width}x{height} pixels of `Canvas`: {error}"),
                };
                SoftBufferError::PlatformError(Some(message), None)
            })?;

        Ok(image_data
            .data()
            .0
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&[r, g, b, a]| Pixel { r, g, b, a })
            .collect())
    }
}

/// The name and message of a JavaScript exception.
struct JsError {
    name: String,
    message: String,
}

impl JsError {
    fn new(error: &JsValue) -> Self {
        let get = |key: &str| Reflect::get(error, &key.into()).ok()?.as_string();
        Self {
            name: get("name").unwrap_or_else(|| "Error".to_string()),
            message: get("message")
                .or_else(|| error.as_string())
                .unwrap_or_default(),
        }
    }
}

impl fmt::Display for JsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.name, self.message)
    }
}

impl Canvas {
    fn set_width(&self, width: u32) {
        match self {
            Self::Canvas { canvas, .. } => canvas.set_width(width),
            Self::OffscreenCanvas { canvas, .. } => canvas.set_width(width),
        }
    }

    fn set_height(&self, height: u32) {
        match self {
            Self::Canvas { canvas, .. } => canvas.set_height(height),
            Self::OffscreenCanvas { canvas, .. } => canvas.set_height(height),
        }
    }

    fn get_image_data(&self, sx: f64, sy: f64, sw: f64, sh: f64) -> Result<ImageData, JsValue> {
        match self {
            Canvas::Canvas { ctx, .. } => ctx.get_image_data(sx, sy, sw, sh),
            Canvas::OffscreenCanvas { ctx, .. } => ctx.get_image_data(sx, sy, sw, sh),
        }
    }

    // NOTE: suppress the lint because we mirror `CanvasRenderingContext2D.putImageData()`, and
    // this is just an internal API used by this module only, so it's not too relevant.
    #[allow(clippy::too_many_arguments)]
    fn put_image_data(
        &self,
        imagedata: &ImageData,
        dx: f64,
        dy: f64,
        dirty_x: f64,
        dirty_y: f64,
        width: f64,
        height: f64,
    ) -> Result<(), JsValue> {
        match self {
            Self::Canvas { ctx, .. } => ctx
                .put_image_data_with_dirty_x_and_dirty_y_and_dirty_width_and_dirty_height(
                    imagedata, dx, dy, dirty_x, dirty_y, width, height,
                ),
            Self::OffscreenCanvas { ctx, .. } => ctx
                .put_image_data_with_dirty_x_and_dirty_y_and_dirty_width_and_dirty_height(
                    imagedata, dx, dy, dirty_x, dirty_y, width, height,
                ),
        }
    }
}

#[derive(Debug)]
pub struct BufferImpl<'surface> {
    canvas: &'surface Canvas,
    buffer: &'surface mut util::PixelBuffer,
    #[cfg(target_feature = "atomics")]
    upload: &'surface mut Option<js_sys::Uint8ClampedArray>,
    buffer_presented: &'surface mut bool,
    size: Option<(NonZeroU32, NonZeroU32)>,
}

impl BufferInterface for BufferImpl<'_> {
    fn byte_stride(&self) -> NonZeroU32 {
        NonZeroU32::new(self.width().get() * 4).unwrap()
    }

    fn width(&self) -> NonZeroU32 {
        self.size
            .expect("must set size of surface before calling `width()` on the buffer")
            .0
    }

    fn height(&self) -> NonZeroU32 {
        self.size
            .expect("must set size of surface before calling `height()` on the buffer")
            .1
    }

    fn pixels_mut(&mut self) -> &mut [Pixel] {
        self.buffer
    }

    fn age(&self) -> u8 {
        if *self.buffer_presented {
            1
        } else {
            0
        }
    }

    /// Push the buffer to the canvas.
    fn present_with_damage(self, damage: &[Rect]) -> Result<(), SoftBufferError> {
        let (buffer_width, buffer_height) = self
            .size
            .expect("Must set size of surface before calling `present_with_damage()`");

        let mut clipped = damage
            .iter()
            .filter_map(|r| util::clamp_rect(*r, buffer_width, buffer_height))
            .peekable();
        if clipped.peek().is_none() {
            return Ok(());
        }
        let bitmap: &[u8] = {
            let ptr = self.buffer.as_ptr();
            let len = self.buffer.len();
            // SAFETY: `Pixel` can be reinterpreted as 4 `u8`s.
            unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len * 4) }
        };

        #[cfg(target_feature = "atomics")]
        #[allow(non_local_definitions)]
        let result = {
            // When using atomics, the underlying memory becomes `SharedArrayBuffer`,
            // which can't be shared with `ImageData`.
            use js_sys::Uint8ClampedArray;
            use wasm_bindgen::prelude::wasm_bindgen;

            #[wasm_bindgen]
            extern "C" {
                #[wasm_bindgen(js_name = ImageData)]
                type ImageDataExt;

                #[wasm_bindgen(catch, constructor, js_class = ImageData)]
                fn new(array: &Uint8ClampedArray, sw: u32) -> Result<ImageDataExt, JsValue>;
            }

            let len = u32::try_from(bitmap.len())
                .swbuf_err("Canvas upload exceeds typed array limits")?;
            let array = self
                .upload
                .get_or_insert_with(|| Uint8ClampedArray::new_with_length(len));
            array.copy_from(bitmap);
            ImageDataExt::new(array, buffer_width.get())
                .map(JsValue::from)
                .map(ImageData::unchecked_from_js)
        };
        #[cfg(not(target_feature = "atomics"))]
        let result =
            ImageData::new_with_u8_clamped_array(wasm_bindgen::Clamped(bitmap), buffer_width.get());
        let image_data = result.ok().swbuf_err("Failed to create canvas ImageData")?;

        for rect in clipped {
            self.canvas
                .put_image_data(
                    &image_data,
                    0.0,
                    0.0,
                    rect.x.into(),
                    rect.y.into(),
                    rect.width.get().into(),
                    rect.height.get().into(),
                )
                .ok()
                .swbuf_err("Failed to update canvas")?;
        }

        *self.buffer_presented = true;

        Ok(())
    }
}
