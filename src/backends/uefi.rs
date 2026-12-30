//! Implementation of software buffering for UEFI, using the Graphics Output Protocol (GOP).
//!
//! Frames are drawn with the protocol's `Blt` function. Unlike writing to the frame buffer, it works
//! in every graphics mode, whatever the mode's pixel format and row length are.

use std::ffi::c_void;
use std::marker::PhantomData;
use std::num::NonZeroU32;
use std::ptr::NonNull;

use r_efi::efi::Status;
use r_efi::protocols::graphics_output as gop;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};

use crate::backend_dispatch::SurfaceDispatch;
use crate::backend_interface::*;
use crate::error::{InitError, SwResultExt};
use crate::{util, AlphaMode, Pixel, Rect, SoftBufferError, Surface};

// `Blt` is given pointers to `Pixel`s. Both types are blue, green, red and a fourth byte, which is
// the alpha of a `Pixel` and is reserved in UEFI.
const _: () = {
    assert!(size_of::<Pixel>() == size_of::<gop::BltPixel>());
    assert!(align_of::<Pixel>() >= align_of::<gop::BltPixel>());
    assert!(std::mem::offset_of!(Pixel, b) == std::mem::offset_of!(gop::BltPixel, blue));
    assert!(std::mem::offset_of!(Pixel, g) == std::mem::offset_of!(gop::BltPixel, green));
    assert!(std::mem::offset_of!(Pixel, r) == std::mem::offset_of!(gop::BltPixel, red));
};

/// A screen of the UEFI firmware, for [`Surface::from_uefi_graphics_output`].
///
/// This is a pointer to an `EFI_GRAPHICS_OUTPUT_PROTOCOL`, which is what UEFI has in place of a
/// window. `raw-window-handle` has no type for it, so the [`HasDisplayHandle`] and
/// [`HasWindowHandle`] implementations return [`HandleError::NotSupported`]. They only exist because
/// the methods of [`Surface`] require them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UefiGraphicsOutput {
    protocol: NonNull<gop::Protocol>,
}

impl UefiGraphicsOutput {
    /// Wrap a pointer to an `EFI_GRAPHICS_OUTPUT_PROTOCOL`.
    ///
    /// This is the protocol's interface, which `LocateProtocol` or `OpenProtocol` returned, and not
    /// the `EFI_HANDLE` that it is installed on.
    ///
    /// # Safety
    ///
    /// `protocol` must point to an `EFI_GRAPHICS_OUTPUT_PROTOCOL`. Whenever a [`Surface`] that was
    /// created from it, or a [`Buffer`][crate::Buffer] of that surface, is used:
    ///
    /// - The protocol must still be installed.
    /// - `ExitBootServices` must not have been called, since it ends the protocol.
    /// - The task priority level must be at most `TPL_NOTIFY`.
    ///
    /// Dropping them doesn't use the protocol, so it is allowed at any time that the program's
    /// global allocator can free memory.
    pub const unsafe fn new(protocol: NonNull<c_void>) -> Self {
        Self {
            protocol: protocol.cast(),
        }
    }

    /// The pointer that this was created with.
    pub const fn as_ptr(&self) -> NonNull<c_void> {
        self.protocol.cast()
    }

    /// The graphics mode that the screen is in.
    fn mode(&self) -> Result<Mode, SoftBufferError> {
        // SAFETY: The creator of `self` promised that the protocol is usable. The firmware sets
        // `mode` before it installs the protocol.
        let mode = unsafe { (*self.protocol.as_ptr()).mode };
        let mode = NonNull::new(mode).swbuf_err("The UEFI screen has no graphics mode")?;
        // SAFETY: As above, and the pointer isn't null.
        let gop::Mode {
            mode: number, info, ..
        } = unsafe { mode.read() };
        let info = NonNull::new(info).swbuf_err("The UEFI screen has no graphics mode")?;
        // SAFETY: The protocol keeps the description of the current mode here. It isn't null.
        let info = unsafe { info.read() };
        Ok(Mode {
            number,
            width: info.horizontal_resolution,
            height: info.vertical_resolution,
        })
    }

    /// Copy a rectangle between `pixels` and the same position on the screen.
    ///
    /// # Safety
    ///
    /// `pixels` must be valid for reading and writing rows of `byte_stride` bytes, and the
    /// rectangle must be inside of them.
    unsafe fn blt(
        &self,
        operation: gop::BltOperation,
        pixels: *mut Pixel,
        byte_stride: usize,
        rect: Rect,
    ) -> Result<(), SoftBufferError> {
        let (x, y) = (rect.x as usize, rect.y as usize);
        let protocol = self.protocol.as_ptr();
        // SAFETY: The creator of `self` promised that the protocol is usable. The caller promised
        // that the rectangle is inside of `pixels`, whose layout was checked above. The firmware
        // checks the rectangle against the screen.
        let status = unsafe {
            ((*protocol).blt)(
                protocol,
                pixels.cast(),
                operation,
                x,
                y,
                x,
                y,
                rect.width.get() as usize,
                rect.height.get() as usize,
                byte_stride,
            )
        };
        if status == Status::SUCCESS {
            Ok(())
        } else {
            Err(SoftBufferError::PlatformError(
                Some(format!("The UEFI screen returned {:#x}", status.as_usize())),
                None,
            ))
        }
    }
}

impl HasDisplayHandle for UefiGraphicsOutput {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Err(HandleError::NotSupported)
    }
}

impl HasWindowHandle for UefiGraphicsOutput {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        Err(HandleError::NotSupported)
    }
}

/// UEFI has no window system, so a surface is a whole screen.
impl Surface<UefiGraphicsOutput, UefiGraphicsOutput> {
    /// Creates a new surface that draws on a screen of the UEFI firmware.
    ///
    /// Use this instead of [`Surface::new`], which can't be given a UEFI screen until
    /// `raw-window-handle` has a type for it.
    ///
    /// Use the resolution of the current graphics mode as the size of the surface. If the program
    /// changes the mode, call [`Surface::resize`] with the new resolution. The next frame is then
    /// presented whole, whatever its damage is, as changing the mode clears the screen. Setting the
    /// mode that the screen is already in clears it too, but can't be noticed: present a whole frame
    /// after that, and after anything else drew on the screen, such as the firmware's text console.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use std::ffi::c_void;
    /// use std::num::NonZeroU32;
    /// use std::ptr::NonNull;
    ///
    /// use softbutter::{Pixel, SoftBufferError, Surface, UefiGraphicsOutput};
    ///
    /// /// # Safety
    /// ///
    /// /// `protocol` must be an `EFI_GRAPHICS_OUTPUT_PROTOCOL`, and boot services must be active.
    /// unsafe fn draw(
    ///     protocol: NonNull<c_void>,
    ///     width: NonZeroU32,
    ///     height: NonZeroU32,
    /// ) -> Result<(), SoftBufferError> {
    ///     // SAFETY: The surface is only used in this function.
    ///     let screen = unsafe { UefiGraphicsOutput::new(protocol) };
    ///     let mut surface = Surface::from_uefi_graphics_output(screen)?;
    ///     surface.resize(width, height)?;
    ///
    ///     let mut buffer = surface.next_buffer()?;
    ///     buffer.pixels().fill(Pixel::new_rgb(0x00, 0x80, 0xff));
    ///     buffer.present()
    /// }
    /// ```
    pub fn from_uefi_graphics_output(screen: UefiGraphicsOutput) -> Result<Self, SoftBufferError> {
        Ok(Self {
            surface_impl: Box::new(SurfaceDispatch::Uefi(UefiImpl {
                screen,
                size: None,
                pixels: util::PixelBuffer(Vec::new()),
                presented: false,
                shown_in: None,
                window_handle: screen,
                _display: PhantomData,
            })),
            valid_history: 0,
            alpha_mode: AlphaMode::default(),
            _marker: PhantomData,
        })
    }
}

/// A graphics mode of a screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mode {
    number: u32,
    width: u32,
    height: u32,
}

impl Mode {
    /// The part of a buffer that the screen shows in this mode, or `None` if it shows nothing.
    fn visible(&self, size: Size) -> Option<Rect> {
        Some(Rect {
            x: 0,
            y: 0,
            width: NonZeroU32::new(size.width.get().min(self.width))?,
            height: NonZeroU32::new(size.height.get().min(self.height))?,
        })
    }
}

/// The size of the buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Size {
    width: NonZeroU32,
    height: NonZeroU32,
    byte_stride: NonZeroU32,
}

#[derive(Debug)]
pub struct UefiImpl<D, W> {
    screen: UefiGraphicsOutput,

    /// The size of `pixels`, once it is known.
    size: Option<Size>,

    /// The buffer that is drawn to. The firmware has its own copy of what is on the screen.
    pixels: util::PixelBuffer,

    /// Whether `pixels` is the last frame that was presented.
    presented: bool,

    /// The mode that the last frame was presented in.
    shown_in: Option<Mode>,

    /// The underlying window handle.
    window_handle: W,

    /// The underlying display handle.
    _display: PhantomData<D>,
}

impl<D: HasDisplayHandle, W: HasWindowHandle> SurfaceInterface<D, W> for UefiImpl<D, W> {
    type Context = D;
    type Buffer<'surface>
        = BufferImpl<'surface>
    where
        Self: 'surface;

    fn new(window: W, _display: &D) -> Result<Self, InitError<W>> {
        // `raw-window-handle` has no handle for a UEFI screen yet. Once it does, get the protocol
        // from it here, and let `UefiGraphicsOutput` return that handle.
        Err(InitError::Unsupported(window))
    }

    #[inline]
    fn window(&self) -> &W {
        &self.window_handle
    }

    #[inline]
    fn supports_alpha_mode(&self, alpha_mode: AlphaMode) -> bool {
        // There is nothing below the screen to blend with, and the fourth byte is reserved.
        matches!(alpha_mode, AlphaMode::Opaque | AlphaMode::Ignored)
    }

    fn configure(
        &mut self,
        width: NonZeroU32,
        height: NonZeroU32,
        _alpha_mode: AlphaMode,
    ) -> Result<(), SoftBufferError> {
        let out_of_range = SoftBufferError::SizeOutOfRange { width, height };
        let Some(byte_stride) = util::checked_byte_stride(width.get()).and_then(NonZeroU32::new)
        else {
            return Err(out_of_range);
        };
        let size = Size {
            width,
            height,
            byte_stride,
        };
        if self.size == Some(size) {
            return Ok(());
        }
        let Some(len) =
            (byte_stride.get() as usize / size_of::<Pixel>()).checked_mul(height.get() as usize)
        else {
            return Err(out_of_range);
        };

        // If this fails, then the buffer of the previous size stays usable.
        self.pixels
            .0
            .try_reserve_exact(len.saturating_sub(self.pixels.len()))
            .swbuf_err("Failed to allocate the buffer")?;
        self.pixels.clear();
        self.pixels.resize(len, Pixel::INIT);
        self.presented = false;
        self.size = Some(size);
        Ok(())
    }

    fn next_buffer(&mut self, _alpha_mode: AlphaMode) -> Result<BufferImpl<'_>, SoftBufferError> {
        Ok(BufferImpl {
            screen: self.screen,
            size: self
                .size
                .expect("Must set size of surface before calling `next_buffer()`"),
            pixels: &mut self.pixels,
            presented: &mut self.presented,
            shown_in: &mut self.shown_in,
        })
    }

    fn fetch(&mut self) -> Result<Vec<Pixel>, SoftBufferError> {
        let size = self
            .size
            .expect("Must set size of surface before calling `fetch()`");
        let width = size.width.get() as usize;
        // The size without padding is smaller than that of the buffer, which didn't overflow.
        let len = width * size.height.get() as usize;

        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(len)
            .swbuf_err("Failed to allocate the pixels to fetch")?;
        pixels.resize(len, Pixel::new_rgb(0, 0, 0));

        if let Some(rect) = self.screen.mode()?.visible(size) {
            // SAFETY: `pixels` has as many rows as the surface, which are `width` pixels long and
            // have no padding. `rect` is at most as large as the surface.
            unsafe {
                self.screen.blt(
                    gop::BLT_VIDEO_TO_BLT_BUFFER,
                    pixels.as_mut_ptr(),
                    width * size_of::<Pixel>(),
                    rect,
                )
            }?;
            // The firmware may return anything in the reserved byte.
            for pixel in &mut pixels {
                pixel.a = 0xff;
            }
        }
        Ok(pixels)
    }
}

#[derive(Debug)]
pub struct BufferImpl<'surface> {
    screen: UefiGraphicsOutput,
    size: Size,
    pixels: &'surface mut util::PixelBuffer,
    presented: &'surface mut bool,
    shown_in: &'surface mut Option<Mode>,
}

impl BufferInterface for BufferImpl<'_> {
    #[inline]
    fn byte_stride(&self) -> NonZeroU32 {
        self.size.byte_stride
    }

    #[inline]
    fn width(&self) -> NonZeroU32 {
        self.size.width
    }

    #[inline]
    fn height(&self) -> NonZeroU32 {
        self.size.height
    }

    #[inline]
    fn pixels_mut(&mut self) -> &mut [Pixel] {
        self.pixels
    }

    fn age(&self) -> u8 {
        u8::from(*self.presented)
    }

    fn present_with_damage(self, damage: &[Rect]) -> Result<(), SoftBufferError> {
        *self.presented = false;
        // The program may have changed the mode since the last frame, even since this buffer was
        // acquired.
        let mode = self.screen.mode()?;
        if let Some(visible) = mode.visible(self.size) {
            let whole = [visible];
            let damage = match *self.shown_in {
                // Changing the mode cleared the screen, so the parts that aren't damaged are gone.
                Some(shown_in) if shown_in != mode => &whole,
                _ => damage,
            };
            for rect in damage
                .iter()
                .filter_map(|rect| util::clamp_rect(*rect, visible.width, visible.height))
            {
                // SAFETY: `pixels` has `height` rows of `byte_stride` bytes, and `rect` was clamped
                // to them. The firmware only reads from it.
                unsafe {
                    self.screen.blt(
                        gop::BLT_BUFFER_TO_VIDEO,
                        self.pixels.as_mut_ptr(),
                        self.size.byte_stride.get() as usize,
                        rect,
                    )
                }?;
            }
        }
        *self.shown_in = Some(mode);
        *self.presented = true;
        Ok(())
    }
}
