use crate::{
    backend_interface::*,
    error::{InitError, SwResultExt},
    util, AlphaMode, Pixel, Rect, SoftBufferError,
};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::{
    num::{NonZeroI32, NonZeroU32},
    sync::{Arc, Mutex},
};
use wayland_client::{
    backend::{Backend, ObjectId, WaylandError},
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_registry, wl_shm, wl_surface},
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
};

mod buffer;
use buffer::{get_pool_size, WaylandBuffer};

struct State;

#[derive(Debug)]
pub struct WaylandDisplayImpl<D: ?Sized> {
    conn: Connection,
    event_queue: Mutex<EventQueue<State>>,
    qh: QueueHandle<State>,
    shm: wl_shm::WlShm,

    /// The object that owns the display handle.
    ///
    /// This has to be dropped *after* the `conn` field, because the `conn` field implicitly borrows
    /// this. This is done by placing this field last, see:
    /// <https://doc.rust-lang.org/std/ops/trait.Drop.html#drop-order>
    _display: D,
    // NO FIELDS AFTER THIS!
}

impl<D: HasDisplayHandle + ?Sized> ContextInterface<D> for Arc<WaylandDisplayImpl<D>> {
    fn new(display: D) -> Result<Self, InitError<D>>
    where
        D: Sized,
    {
        let raw = display.display_handle()?.as_raw();
        let RawDisplayHandle::Wayland(w) = raw else {
            return Err(InitError::Unsupported(display));
        };

        let backend = unsafe { Backend::from_foreign_display(w.display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let (globals, event_queue) =
            registry_queue_init(&conn).swbuf_err("Failed to make round trip to server")?;
        let qh = event_queue.handle();
        let shm: wl_shm::WlShm = globals
            .bind(&qh, 1..=1, ())
            .swbuf_err("Failed to instantiate Wayland Shm")?;

        // If `wl_fixes` is supported, destroy registry using it.
        // We don't need the registry anymore.
        globals.destroy();

        Ok(Arc::new(WaylandDisplayImpl {
            conn,
            event_queue: Mutex::new(event_queue),
            qh,
            shm,
            _display: display,
        }))
    }
}

impl<D: ?Sized> Drop for WaylandDisplayImpl<D> {
    fn drop(&mut self) {
        if self.shm.version() >= 2 {
            self.shm.release();
        }
    }
}

#[derive(Debug)]
pub struct WaylandImpl<D: ?Sized, W> {
    surface: wl_surface::WlSurface,
    buffers: Vec<WaylandBuffer>,
    size: Option<(NonZeroI32, NonZeroI32)>,

    /// The pointer to the window object.
    ///
    /// This has to be dropped *after* the `surface` field, because the `surface` field implicitly
    /// borrows this. This is done by placing this field last, see:
    /// <https://doc.rust-lang.org/std/ops/trait.Drop.html#drop-order>
    window_handle: W,
    /// Drop the display last.
    display: Arc<WaylandDisplayImpl<D>>,
    // NO FIELDS AFTER THIS!
}

impl<D: HasDisplayHandle + ?Sized, W: HasWindowHandle> SurfaceInterface<D, W>
    for WaylandImpl<D, W>
{
    type Context = Arc<WaylandDisplayImpl<D>>;
    type Buffer<'surface>
        = BufferImpl<'surface>
    where
        Self: 'surface;

    fn new(window: W, display: &Arc<WaylandDisplayImpl<D>>) -> Result<Self, InitError<W>> {
        // Get the raw Wayland window.
        let raw = window.window_handle()?.as_raw();
        let RawWindowHandle::Wayland(w) = raw else {
            return Err(InitError::Unsupported(window));
        };

        let surface_id = unsafe {
            ObjectId::from_ptr(
                wl_surface::WlSurface::interface(),
                w.surface.as_ptr().cast(),
            )
        }
        .swbuf_err("Failed to create proxy for surface ID.")?;
        let surface = wl_surface::WlSurface::from_id(&display.conn, surface_id)
            .swbuf_err("Failed to create proxy for surface ID.")?;
        Ok(Self {
            display: display.clone(),
            surface,
            buffers: Vec::new(),
            size: None,
            window_handle: window,
        })
    }

    #[inline]
    fn window(&self) -> &W {
        &self.window_handle
    }

    #[inline]
    fn supports_alpha_mode(&self, alpha_mode: AlphaMode) -> bool {
        matches!(
            alpha_mode,
            AlphaMode::Opaque | AlphaMode::Ignored | AlphaMode::Premultiplied
        )
    }

    fn configure(
        &mut self,
        width: NonZeroU32,
        height: NonZeroU32,
        _alpha_mode: AlphaMode,
    ) -> Result<(), SoftBufferError> {
        self.size = Some(
            (|| {
                let width = NonZeroI32::try_from(width).ok()?;
                let height = NonZeroI32::try_from(height).ok()?;
                // Reject sizes whose pool does not fit in an `i32` here, so that `resize()`
                // reports them instead of `next_buffer()` failing later.
                get_pool_size(width.get(), height.get())?;
                Some((width, height))
            })()
            .ok_or(SoftBufferError::SizeOutOfRange { width, height })?,
        );
        Ok(())
    }

    fn next_buffer(&mut self, alpha_mode: AlphaMode) -> Result<BufferImpl<'_>, SoftBufferError> {
        // This is documented as `0xXXRRGGBB` on a little-endian machine, which means a byte
        // order of `[B, G, R, X]`.
        let format = match alpha_mode {
            AlphaMode::Opaque | AlphaMode::Ignored => wl_shm::Format::Xrgb8888,
            AlphaMode::Premultiplied => wl_shm::Format::Argb8888,
            AlphaMode::Postmultiplied => unreachable!("unsupported alpha format"),
        };

        let (width, height) = self
            .size
            .expect("Must set size of surface before calling `next_buffer()`");

        // Winit (or another owner of the display) reads the Wayland socket. Handle the releases that
        // it queued before choosing a buffer, without waiting for a certain buffer or holding the
        // lock of the shared queue across a read.
        self.display
            .event_queue
            .lock()
            .unwrap_or_else(|x| x.into_inner())
            .dispatch_pending(&mut State)
            .swbuf_err("Failed to dispatch Wayland buffer releases")?;

        let (width, height) = (width.get(), height.get());
        let display = &self.display;
        let back = acquire_buffer(&mut self.buffers, WaylandBuffer::released, || {
            WaylandBuffer::new(&display.shm, width, height, format, &display.qh)
        })?;
        back.configure(width, height, format)?;
        // A buffer that is dropped instead of presented may hold a part of a frame.
        let age = std::mem::take(&mut back.age);

        Ok(BufferImpl {
            event_queue: &self.display.event_queue,
            surface: &self.surface,
            buffers: &mut self.buffers,
            width,
            height,
            age,
        })
    }
}

/// The usual two buffers, and a spare one. A compositor can keep the buffer of a covered window
/// and release newer ones first.
const MAX_BUFFERS: usize = 3;

/// Moves a released buffer to the end, or creates one if the compositor holds them all.
///
/// The buffers are ordered from the oldest to the one that is drawn into.
fn acquire_buffer<T, E>(
    buffers: &mut Vec<T>,
    released: impl Fn(&T) -> bool,
    create: impl FnOnce() -> Result<T, E>,
) -> Result<&mut T, E> {
    // Prefer the most recent contents for incremental redraw.
    if let Some(index) = buffers.iter().rposition(released) {
        buffers[index..].rotate_left(1);
    } else {
        let buffer = create()?;
        if buffers.len() == MAX_BUFFERS {
            // `wl_surface.attach` allows destroying a `wl_buffer` before its release if its storage
            // isn't changed or used again. Each buffer has its own file and mapping.
            buffers.remove(0);
        }
        buffers.push(buffer);
    }
    Ok(buffers.last_mut().unwrap())
}

/// The age of a buffer once another one is presented.
///
/// Zero means unknown contents, which includes frames that are too old to count.
fn next_age(age: u8) -> u8 {
    if age == 0 {
        0
    } else {
        age.wrapping_add(1)
    }
}

#[derive(Debug)]
pub struct BufferImpl<'surface> {
    event_queue: &'surface Mutex<EventQueue<State>>,
    surface: &'surface wl_surface::WlSurface,
    /// The one to draw into is last.
    buffers: &'surface mut Vec<WaylandBuffer>,
    width: i32,
    height: i32,
    age: u8,
}

impl BufferInterface for BufferImpl<'_> {
    fn byte_stride(&self) -> NonZeroU32 {
        NonZeroU32::new(util::byte_stride(self.width as u32)).unwrap()
    }

    fn width(&self) -> NonZeroU32 {
        NonZeroU32::new(self.width as u32).unwrap()
    }

    fn height(&self) -> NonZeroU32 {
        NonZeroU32::new(self.height as usize as u32).unwrap()
    }

    #[inline]
    fn pixels_mut(&mut self) -> &mut [Pixel] {
        self.buffers.last_mut().unwrap().mapped_mut()
    }

    fn age(&self) -> u8 {
        self.age
    }

    fn present_with_damage(self, damage: &[Rect]) -> Result<(), SoftBufferError> {
        self.event_queue
            .lock()
            .unwrap_or_else(|x| x.into_inner())
            .dispatch_pending(&mut State)
            .swbuf_err("Failed to dispatch Wayland buffer releases")?;

        let (front, older) = self.buffers.split_last_mut().unwrap();
        front.attach(self.surface);

        // Like Mesa's EGL/WSI implementation, we damage the whole buffer with `i32::MAX` if
        // the compositor doesn't support `damage_buffer`.
        // https://bugs.freedesktop.org/show_bug.cgi?id=78190
        if self.surface.version() < 4 {
            self.surface.damage(0, 0, i32::MAX, i32::MAX);
        } else {
            for rect in damage {
                // Damage that falls outside the surface is ignored, so we don't need to clamp the
                // rect manually.
                // https://wayland.freedesktop.org/docs/html/apa.html#protocol-spec-wl_surface
                let x = util::to_i32_saturating(rect.x);
                let y = util::to_i32_saturating(rect.y);
                let width = util::to_i32_saturating(rect.width.get());
                let height = util::to_i32_saturating(rect.height.get());

                // Introduced in version 4, it is an error to use this request in version 3 or lower.
                self.surface.damage_buffer(x, y, width, height);
            }
        }

        self.surface.commit();

        match self
            .event_queue
            .lock()
            .unwrap_or_else(|x| x.into_inner())
            .flush()
        {
            Ok(()) => {}
            // The display owner will retry writes when the socket is writable.
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e).swbuf_err("Failed to flush Wayland frame"),
        }
        front.age = 1;
        for buffer in older {
            buffer.age = next_age(buffer.age);
        }

        Ok(())
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut State,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        // Ignore globals added after initialization
    }
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(
        _: &mut State,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;

    fn acquire<T>(
        buffers: &mut Vec<T>,
        released: impl Fn(&T) -> bool,
        create: impl FnOnce() -> T,
    ) -> &mut T {
        acquire_buffer(buffers, released, || Ok::<_, Infallible>(create())).unwrap()
    }

    #[test]
    fn prefer_recently_presented_buffer() {
        let mut buffers = vec![1, 2, 3];
        assert_eq!(*acquire(&mut buffers, |_| true, || panic!("grew pool")), 3);
    }

    #[test]
    fn a_covered_surface_can_reuse_a_newer_buffer() {
        let mut buffers = vec![1, 2];
        let unneeded = || panic!("unnecessary allocation");
        assert_eq!(*acquire(&mut buffers, |&id| id == 2, unneeded), 2);
        assert_eq!(*acquire(&mut buffers, |&id| id == 1, unneeded), 1);
        assert_eq!(buffers, [2, 1]);
    }

    #[test]
    fn a_retained_buffer_does_not_force_repeated_allocations() {
        let mut buffers = Vec::new();
        for id in 1..=3 {
            assert_eq!(*acquire(&mut buffers, |_| false, || id), id);
        }
        for i in 0..512 {
            let released = 2 + (i % 2);
            let next = acquire(&mut buffers, |&id| id == released, || panic!("grew pool"));
            assert_eq!(*next, released);
        }
        assert_eq!(buffers, [1, 2, 3]);
    }

    #[test]
    fn exhaustion_retires_the_oldest_storage_without_writing_to_it() {
        let held = Arc::new(1);
        let mut buffers = vec![held.clone(), Arc::new(2), Arc::new(3)];
        let fresh = acquire(&mut buffers, |_| false, || Arc::new(4));
        assert_eq!(**fresh, 4);
        assert_eq!(buffers.len(), 3);
        assert_eq!(Arc::strong_count(&held), 1);
        assert_eq!(*held, 1);
        assert_eq!(*buffers[0], 2);
    }

    #[test]
    fn a_failed_allocation_keeps_the_buffers() {
        let mut buffers = vec![1, 2, 3];
        assert_eq!(
            acquire_buffer(&mut buffers, |_| false, || Err("full")),
            Err("full")
        );
        assert_eq!(buffers, [1, 2, 3]);
    }

    #[test]
    fn age_overflow_requires_a_full_repaint_until_presented_again() {
        assert_eq!(next_age(1), 2);
        assert_eq!(next_age(254), 255);
        assert_eq!(next_age(255), 0);
        assert_eq!(next_age(0), 0);
    }
}
