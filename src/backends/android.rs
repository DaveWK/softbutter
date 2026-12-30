//! Implementation of software buffering for Android.

use std::marker::PhantomData;
use std::num::{NonZeroI32, NonZeroU32};

use ndk::{hardware_buffer_format::HardwareBufferFormat, native_window::NativeWindow};
#[cfg(doc)]
use raw_window_handle::AndroidNdkWindowHandle;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawWindowHandle};

use crate::error::{InitError, SwResultExt};
use crate::{util, AlphaMode, BufferInterface, Pixel, Rect, SoftBufferError, SurfaceInterface};

/// The handle to a window for software buffering.
#[derive(Debug)]
pub struct AndroidImpl<D, W> {
    native_window: NativeWindow,
    size: Option<(NonZeroU32, NonZeroU32)>,
    pixels: util::PixelBuffer,
    window: W,
    _display: PhantomData<D>,
}

impl<D: HasDisplayHandle, W: HasWindowHandle> SurfaceInterface<D, W> for AndroidImpl<D, W> {
    type Context = D;
    type Buffer<'surface>
        = BufferImpl<'surface>
    where
        Self: 'surface;

    /// Create a new [`AndroidImpl`] from an [`AndroidNdkWindowHandle`].
    fn new(window: W, _display: &Self::Context) -> Result<Self, InitError<W>> {
        let raw = window.window_handle()?.as_raw();
        let RawWindowHandle::AndroidNdk(a) = raw else {
            return Err(InitError::Unsupported(window));
        };

        // Acquire a new owned reference to the window, that will be freed on drop.
        // SAFETY: We have confirmed that the window handle is valid.
        let native_window = unsafe { NativeWindow::clone_from_ptr(a.a_native_window.cast()) };

        Ok(Self {
            native_window,
            size: None,
            pixels: util::PixelBuffer(Vec::new()),
            _display: PhantomData,
            window,
        })
    }

    #[inline]
    fn window(&self) -> &W {
        &self.window
    }

    #[inline]
    fn supports_alpha_mode(&self, alpha_mode: AlphaMode) -> bool {
        matches!(alpha_mode, AlphaMode::Opaque | AlphaMode::Ignored)
    }

    /// Also changes the pixel format.
    fn configure(
        &mut self,
        width: NonZeroU32,
        height: NonZeroU32,
        alpha_mode: AlphaMode,
    ) -> Result<(), SoftBufferError> {
        let size = (width, height);
        if self.size == Some(size) {
            return Ok(());
        }
        let (width, height) = (|| {
            let width = NonZeroI32::try_from(width).ok()?;
            let height = NonZeroI32::try_from(height).ok()?;
            Some((width, height))
        })()
        .ok_or(SoftBufferError::SizeOutOfRange { width, height })?;

        // Default is typically R5G6B5 16bpp, switch to 32bpp
        let pixel_format = match alpha_mode {
            AlphaMode::Opaque | AlphaMode::Ignored => HardwareBufferFormat::R8G8B8X8_UNORM,
            AlphaMode::Premultiplied => todo!("HardwareBufferFormat::R8G8B8A8_UNORM"),
            AlphaMode::Postmultiplied => unreachable!("unsupported alpha format"),
        };

        let len = width.get() as usize * height.get() as usize;
        self.pixels
            .0
            .try_reserve(len.saturating_sub(self.pixels.len()))
            .swbuf_err("Failed to allocate Android staging buffer")?;
        self.native_window
            .set_buffers_geometry(width.into(), height.into(), Some(pixel_format))
            .map_err(|err| {
                SoftBufferError::PlatformError(
                    Some("Failed to set buffer geometry on ANativeWindow".to_owned()),
                    Some(Box::new(err)),
                )
            })?;

        self.pixels.resize(len, Pixel::INIT);
        self.size = Some(size);
        Ok(())
    }

    fn next_buffer(&mut self, _alpha_mode: AlphaMode) -> Result<BufferImpl<'_>, SoftBufferError> {
        let (width, height) = self
            .size
            .expect("Must configure Android surface before drawing");
        Ok(BufferImpl {
            window: &self.native_window,
            buffer: &mut self.pixels,
            width,
            height,
        })
    }
}

#[derive(Debug)]
pub struct BufferImpl<'surface> {
    window: &'surface NativeWindow,
    buffer: &'surface mut util::PixelBuffer,
    width: NonZeroU32,
    height: NonZeroU32,
}

impl BufferInterface for BufferImpl<'_> {
    fn byte_stride(&self) -> NonZeroU32 {
        NonZeroU32::new(self.width.get() * 4).unwrap()
    }
    fn width(&self) -> NonZeroU32 {
        self.width
    }
    fn height(&self) -> NonZeroU32 {
        self.height
    }
    fn pixels_mut(&mut self) -> &mut [Pixel] {
        self.buffer
    }
    fn age(&self) -> u8 {
        0
    }

    fn present_with_damage(self, _damage: &[Rect]) -> Result<(), SoftBufferError> {
        // The NDK guard posts on drop. Acquire it only for a committed frame.
        let mut native = self
            .window
            .lock(None)
            .swbuf_err("Failed to lock ANativeWindow")?;
        let width = self.width.get() as usize;
        let stride = native.stride();
        if native.width() != width
            || native.height() != self.height.get() as usize
            || stride < width
            || !matches!(
                native.format(),
                HardwareBufferFormat::R8G8B8A8_UNORM | HardwareBufferFormat::R8G8B8X8_UNORM
            )
        {
            return Err(SoftBufferError::PlatformError(
                Some("ANativeWindow buffer geometry or format changed".into()),
                None,
            ));
        }
        let dst = native
            .bytes()
            .swbuf_err("Android buffer cannot be mapped")?;
        // SAFETY: Pixel is RGBA on Android, with no internal padding. The
        // independent staging allocation and native window never overlap.
        for (src, row) in self
            .buffer
            .chunks_exact(width)
            .zip(dst.chunks_exact_mut(stride * 4))
        {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    src.as_ptr().cast::<u8>(),
                    row.as_mut_ptr().cast::<u8>(),
                    width * 4,
                );
            }
        }
        Ok(())
    }
}
