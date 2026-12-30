//! Implementation of software buffering for web targets.

#![allow(clippy::uninlined_format_args)]

use js_sys::{Function, Object, Reflect};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};
use web_sys::{ContextAttributes2d, ImageData};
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
    /// The canvas that we're drawing to.
    canvas: Canvas,

    /// The context of the canvas. Whether it has an alpha channel can't be changed later, so it is
    /// only created once the alpha mode is known.
    ctx: Option<Context2d>,

    /// Whether [`AlphaMode::Opaque`] is configured.
    opaque: bool,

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

/// Holding [`HtmlCanvasElement`] or [`OffscreenCanvas`], since they have different types.
#[derive(Debug)]
enum Canvas {
    Canvas(HtmlCanvasElement),
    OffscreenCanvas(OffscreenCanvas),
}

/// The context of a [`Canvas`].
#[derive(Debug)]
struct Context2d {
    kind: Context2dKind,
    /// Whether pixels can be transparent.
    alpha: bool,
}

#[derive(Debug)]
enum Context2dKind {
    Canvas(CanvasRenderingContext2d),
    OffscreenCanvas(OffscreenCanvasRenderingContext2d),
}

impl<D: HasDisplayHandle, W: HasWindowHandle> WebImpl<D, W> {
    fn from_canvas(canvas: Canvas, window: W) -> Self {
        Self {
            canvas,
            ctx: None,
            opaque: false,
            buffer: util::PixelBuffer(Vec::new()),
            #[cfg(target_feature = "atomics")]
            upload: None,
            buffer_presented: false,
            size: None,
            window_handle: window,
            _display: PhantomData,
        }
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

                return Ok(Self::from_canvas(Canvas::OffscreenCanvas(canvas), window));
            }
            _ => return Err(InitError::Unsupported(window)),
        };

        // An unknown context type never creates a context. It is an error if the canvas was
        // transferred, except in Firefox, where only `configure` notices that.
        canvas
            .get_context("softbutter")
            .ok()
            .swbuf_err(CANVAS_TRANSFERRED)?;

        Ok(Self::from_canvas(Canvas::Canvas(canvas), window))
    }

    /// Get the inner window handle.
    #[inline]
    fn window(&self) -> &W {
        &self.window_handle
    }

    #[inline]
    fn supports_alpha_mode(&self, alpha_mode: AlphaMode) -> bool {
        match alpha_mode {
            AlphaMode::Opaque => true,
            AlphaMode::Postmultiplied => self.ctx.as_ref().is_none_or(|ctx| ctx.alpha),
            _ => false,
        }
    }

    /// Resize the canvas to the given dimensions, and create its context the first time.
    fn configure(
        &mut self,
        width: NonZeroU32,
        height: NonZeroU32,
        alpha_mode: AlphaMode,
    ) -> Result<(), SoftBufferError> {
        let opaque = alpha_mode == AlphaMode::Opaque;
        let resized = self.size != Some((width, height));

        if resized {
            let len = width.get() as usize * height.get() as usize;
            self.buffer
                .0
                .try_reserve(len.saturating_sub(self.buffer.len()))
                .swbuf_err("Failed to allocate canvas pixels")?;
        }

        let ctx = match &mut self.ctx {
            Some(ctx) => ctx,
            ctx => ctx.insert(self.canvas.create_context(!opaque)?),
        };
        if !opaque && !ctx.alpha {
            return Err(SoftBufferError::UnsupportedAlphaMode { alpha_mode });
        }

        if resized {
            let len = width.get() as usize * height.get() as usize;
            self.buffer.resize(len, Pixel::INIT);
            self.buffer_presented = false;
            #[cfg(target_feature = "atomics")]
            {
                self.upload = None;
            }
            self.size = Some((width, height));
        }

        // Setting the size also clears the canvas. Do that when it becomes opaque, so that no
        // transparent pixels are left. Pixels that are presented later are opaque already, which
        // `AlphaMode::Opaque` requires, so the alpha channel needn't be written for each frame.
        if resized || (opaque && !self.opaque) {
            self.canvas.set_size(width.get(), height.get());
            if opaque {
                ctx.fill_black(width.get(), height.get());
            }
        }
        self.opaque = opaque;

        Ok(())
    }

    fn next_buffer(&mut self, _alpha_mode: AlphaMode) -> Result<BufferImpl<'_>, SoftBufferError> {
        Ok(BufferImpl {
            ctx: self.ctx.as_ref(),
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
            .ctx
            .as_ref()
            .expect("the context is created before the size is set")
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

const CANVAS_TRANSFERRED: &str = "Canvas already controlled using `OffscreenCanvas`";

impl Canvas {
    /// Get the 2D context of the canvas, and create it with or without an alpha channel if there is
    /// none yet. The options of an existing context can't be changed, the browser ignores them.
    fn create_context(&self, alpha: bool) -> Result<Context2d, SoftBufferError> {
        fn resolve<T: JsCast>(ctx: Option<Object>, name: &str) -> Result<T, SoftBufferError> {
            Ok(ctx
                .swbuf_err(format!(
                    "A canvas context other than `{name}` was already created"
                ))?
                .dyn_into()
                .unwrap_or_else(|_| panic!("`getContext(\"2d\") didn't return a `{name}`")))
        }

        let options = ContextAttributes2d::new();
        options.set_alpha(alpha);

        let (kind, is_new) = match self {
            Self::Canvas(canvas) => {
                let ctx = canvas
                    .get_context_with_context_options("2d", &options)
                    .ok()
                    .swbuf_err(CANVAS_TRANSFERRED)?;
                let ctx = resolve(ctx, "CanvasRenderingContext2d")?;
                (Context2dKind::Canvas(ctx), false)
            }
            Self::OffscreenCanvas(canvas) => {
                let is_new = !reports_attributes("OffscreenCanvasRenderingContext2D")
                    && has_no_context(canvas);
                let ctx = canvas
                    .get_context_with_context_options("2d", &options)
                    .ok()
                    .swbuf_err("The `OffscreenCanvas` was transferred")?;
                let ctx = resolve(ctx, "OffscreenCanvasRenderingContext2d")?;
                (Context2dKind::OffscreenCanvas(ctx), is_new)
            }
        };

        let mut ctx = Context2d { kind, alpha };
        if !is_new {
            ctx.alpha = match ctx.alpha_attribute() {
                Some(alpha) => alpha,
                None => {
                    // A cleared canvas is transparent black, or opaque black without alpha channel.
                    // With protection against fingerprinting, the pixel is random. Don't claim
                    // support for transparency then.
                    self.set_size(1, 1);
                    ctx.get_image_data(0., 0., 1., 1.)
                        .is_ok_and(|image_data| image_data.data().0 == [0; 4])
                }
            };
        }
        Ok(ctx)
    }

    /// Set the size of the canvas. This clears it and resets the state of its context, even if the
    /// size stays the same.
    fn set_size(&self, width: u32, height: u32) {
        match self {
            Self::Canvas(canvas) => {
                canvas.set_width(width);
                canvas.set_height(height);
            }
            Self::OffscreenCanvas(canvas) => {
                canvas.set_width(width);
                canvas.set_height(height);
            }
        }
    }
}

/// Whether contexts of the given class have `getContextAttributes`. In Firefox, those of an
/// `OffscreenCanvas` don't.
fn reports_attributes(class: &str) -> bool {
    Reflect::get(&js_sys::global(), &class.into())
        .and_then(|class| Reflect::get(&class, &"prototype".into()))
        .and_then(|prototype| Reflect::has(&prototype, &"getContextAttributes".into()))
        .unwrap_or(false)
}

/// Whether no context was created for the canvas yet. This clears the canvas if there is one.
fn has_no_context(canvas: &OffscreenCanvas) -> bool {
    // There is no way to ask, but only a canvas without context fails with this error.
    canvas
        .transfer_to_image_bitmap()
        .is_err_and(|error| JsError::new(&error).name == "InvalidStateError")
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

impl Context2d {
    /// Whether the context has an alpha channel, if the browser can tell.
    fn alpha_attribute(&self) -> Option<bool> {
        let ctx: &JsValue = match &self.kind {
            Context2dKind::Canvas(ctx) => ctx,
            Context2dKind::OffscreenCanvas(ctx) => ctx,
        };
        let get_attributes: Function = Reflect::get(ctx, &"getContextAttributes".into())
            .ok()?
            .dyn_into()
            .ok()?;
        let attributes = get_attributes.call0(ctx).ok()?;
        Reflect::get(&attributes, &"alpha".into()).ok()?.as_bool()
    }

    /// Fill a canvas that was just cleared.
    fn fill_black(&self, width: u32, height: u32) {
        // Black is the default color, and clearing also reset clipping and transformations.
        match &self.kind {
            Context2dKind::Canvas(ctx) => ctx.fill_rect(0., 0., width.into(), height.into()),
            Context2dKind::OffscreenCanvas(ctx) => {
                ctx.fill_rect(0., 0., width.into(), height.into())
            }
        }
    }

    fn get_image_data(&self, sx: f64, sy: f64, sw: f64, sh: f64) -> Result<ImageData, JsValue> {
        match &self.kind {
            Context2dKind::Canvas(ctx) => ctx.get_image_data(sx, sy, sw, sh),
            Context2dKind::OffscreenCanvas(ctx) => ctx.get_image_data(sx, sy, sw, sh),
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
        match &self.kind {
            Context2dKind::Canvas(ctx) => ctx
                .put_image_data_with_dirty_x_and_dirty_y_and_dirty_width_and_dirty_height(
                    imagedata, dx, dy, dirty_x, dirty_y, width, height,
                ),
            Context2dKind::OffscreenCanvas(ctx) => ctx
                .put_image_data_with_dirty_x_and_dirty_y_and_dirty_width_and_dirty_height(
                    imagedata, dx, dy, dirty_x, dirty_y, width, height,
                ),
        }
    }
}

#[derive(Debug)]
pub struct BufferImpl<'surface> {
    /// This is only `None` if the size isn't set either.
    ctx: Option<&'surface Context2d>,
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

        let ctx = self
            .ctx
            .expect("the context is created before the size is set");
        for rect in clipped {
            ctx.put_image_data(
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
