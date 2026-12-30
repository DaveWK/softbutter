//! QEMU-only test of the UEFI backend.
//!
//! It draws through `Surface` and `Buffer`, and compares every pixel of the screen, as read back
//! from the firmware, with what should be there.
#![no_main]

use std::alloc::{GlobalAlloc, Layout};
use std::ffi::c_void;
use std::fmt::{self, Write};
use std::num::NonZeroU32;
use std::ptr::{null_mut, NonNull};
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering::Relaxed};

use r_efi::{efi, protocols::graphics_output as gop};
use softbutter::{AlphaMode, Context, Pixel, Rect, SoftBufferError, Surface, UefiGraphicsOutput};

type Rgb = (u8, u8, u8);
type Screen = Surface<UefiGraphicsOutput, UefiGraphicsOutput>;

/// What the screen is filled with before a test draws on it.
const BACKGROUND: Rgb = (9, 60, 111);
/// What the end of padded rows is filled with. It must never be shown.
const PADDING: Pixel = Pixel::new_rgb(255, 0, 255);

const ENTIRE: Rect = Rect {
    x: 0,
    y: 0,
    width: NonZeroU32::MAX,
    height: NonZeroU32::MAX,
};

// The test runner provides QEMU debugcon and isa-debug-exit devices.
struct DebugPort;

impl Write for DebugPort {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            // SAFETY: Guest-only debug console, configured on port 0xe9.
            unsafe { core::arch::asm!("out dx, al", in("dx") 0xe9u16, in("al") byte) };
        }
        Ok(())
    }
}

macro_rules! log {
    ($($arg:tt)*) => {{
        let _ = writeln!(DebugPort, $($arg)*);
    }};
}

fn exit(code: u32) -> ! {
    // SAFETY: The guest test device accepts a 32-bit exit code on port 0xf4.
    unsafe { core::arch::asm!("out dx, eax", in("dx") 0xf4u16, in("eax") code) };
    loop {
        core::hint::spin_loop();
    }
}

/// Null outside of boot services.
static SERVICES: AtomicPtr<efi::BootServices> = AtomicPtr::new(null_mut());

/// Allocates from the firmware. The standard library's own allocator needs its `main`, which gives
/// access to the system table only on nightly Rust.
struct PoolAllocator;

#[global_allocator]
static ALLOCATOR: PoolAllocator = PoolAllocator;

// SAFETY: The pool returns memory that is aligned to 8 bytes and isn't used by anything else.
unsafe impl GlobalAlloc for PoolAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let services = SERVICES.load(Relaxed);
        if services.is_null() || layout.align() > 8 {
            return null_mut();
        }
        let mut memory = null_mut();
        // SAFETY: Boot services are active while the pointer isn't null.
        let status =
            unsafe { ((*services).allocate_pool)(efi::LOADER_DATA, layout.size(), &mut memory) };
        if status == efi::Status::SUCCESS {
            memory.cast()
        } else {
            null_mut()
        }
    }

    unsafe fn dealloc(&self, memory: *mut u8, _: Layout) {
        let services = SERVICES.load(Relaxed);
        if !services.is_null() {
            // SAFETY: Boot services are active, and `alloc` got the memory from the same pool.
            unsafe { ((*services).free_pool)(memory.cast()) };
        }
    }
}

/// Reads and draws on the screen without Softbutter.
struct Firmware {
    screen: *mut gop::Protocol,
    compared: usize,
}

impl Firmware {
    fn mode(&self) -> gop::Mode {
        // SAFETY: The protocol is active, and always has a mode in OVMF.
        unsafe { *(*self.screen).mode }
    }

    fn info(&self) -> gop::ModeInformation {
        // SAFETY: As above.
        unsafe { *self.mode().info }
    }

    fn size(&self) -> (usize, usize) {
        let info = self.info();
        (
            info.horizontal_resolution as usize,
            info.vertical_resolution as usize,
        )
    }

    fn sizes(&self) -> Vec<(u32, usize, usize)> {
        (0..self.mode().max_mode)
            .filter_map(|number| {
                let (mut length, mut info) = (0, null_mut());
                // SAFETY: The protocol is active, and the pointers are valid for writes.
                unsafe {
                    let status =
                        ((*self.screen).query_mode)(self.screen, number, &mut length, &mut info);
                    (status == efi::Status::SUCCESS).then(|| {
                        let info = *info;
                        (
                            number,
                            info.horizontal_resolution as usize,
                            info.vertical_resolution as usize,
                        )
                    })
                }
            })
            .collect()
    }

    fn set_mode(&self, number: u32) {
        // SAFETY: The protocol is active.
        let status = unsafe { ((*self.screen).set_mode)(self.screen, number) };
        assert_eq!(status, efi::Status::SUCCESS);
    }

    fn blt(&self, pixels: &mut [gop::BltPixel], operation: gop::BltOperation) {
        let (width, height) = self.size();
        let expected = if operation == gop::BLT_VIDEO_FILL {
            1
        } else {
            width * height
        };
        assert_eq!(pixels.len(), expected);
        // SAFETY: The buffer has a pixel for each one of the screen, or one to fill it with.
        let status = unsafe {
            ((*self.screen).blt)(
                self.screen,
                pixels.as_mut_ptr(),
                operation,
                0,
                0,
                0,
                0,
                width,
                height,
                width * 4,
            )
        };
        assert_eq!(status, efi::Status::SUCCESS);
    }

    fn fill(&self, (red, green, blue): Rgb) {
        let mut pixel = [gop::BltPixel {
            red,
            green,
            blue,
            reserved: 0,
        }];
        self.blt(&mut pixel, gop::BLT_VIDEO_FILL);
    }

    /// Compare the whole screen with `expected`, which gets the position of a pixel.
    #[track_caller]
    fn check(&mut self, expected: impl Fn(usize, usize) -> Rgb) {
        let (width, height) = self.size();
        let black = gop::BltPixel {
            red: 0,
            green: 0,
            blue: 0,
            reserved: 0,
        };
        let mut pixels = vec![black; width * height];
        self.blt(&mut pixels, gop::BLT_VIDEO_TO_BLT_BUFFER);
        for (y, row) in pixels.chunks_exact(width).enumerate() {
            for (x, pixel) in row.iter().enumerate() {
                let shown = (pixel.red, pixel.green, pixel.blue);
                assert_eq!(shown, expected(x, y), "the screen differs at ({x}, {y})");
            }
        }
        self.compared += pixels.len();
    }
}

/// A different color for each neighboring pixel and frame. The channels differ from each other.
fn pattern(frame: usize, x: usize, y: usize) -> Rgb {
    let red = x * 7 + y * 3 + frame * 50;
    let green = x + y * 11 + (x >> 8) * 5 + frame * 90 + 64;
    let blue = x * 13 + (y >> 8) * 29 + frame * 20 + 130;
    (red as u8, green as u8, blue as u8)
}

fn n(value: usize) -> NonZeroU32 {
    NonZeroU32::new(value as u32).unwrap()
}

fn rect(x: usize, y: usize, width: usize, height: usize) -> Rect {
    Rect {
        x: x as u32,
        y: y as u32,
        width: n(width),
        height: n(height),
    }
}

/// Draw a frame into a new buffer, check the buffer's age and present it.
#[track_caller]
fn draw(surface: &mut Screen, frame: usize, age: u8, damage: &[Rect]) {
    let mut buffer = surface.next_buffer().unwrap();
    assert_eq!(buffer.age(), age, "age before frame {frame}");
    let width = buffer.width().get() as usize;
    for (y, row) in buffer.pixel_rows().enumerate() {
        let (visible, padding) = row.split_at_mut(width);
        for (x, pixel) in visible.iter_mut().enumerate() {
            let (red, green, blue) = pattern(frame, x, y);
            *pixel = Pixel::new_rgb(red, green, blue);
        }
        padding.fill(PADDING);
    }
    buffer.present_with_damage(damage).unwrap();
}

fn frames_and_damage(firmware: &mut Firmware, surface: &mut Screen) {
    firmware.fill(BACKGROUND);

    // The rows of the first size are padded, and those of the second one aren't.
    for (index, (width, height)) in [(7, 5), (16, 9), (3, 2)].into_iter().enumerate() {
        let frame = index * 10;
        firmware.fill(BACKGROUND);
        surface.resize(n(width), n(height)).unwrap();
        let mut buffer = surface.next_buffer().unwrap();
        assert_eq!(buffer.width(), n(width));
        assert_eq!(buffer.height(), n(height));
        let stride = buffer.byte_stride().get() as usize;
        assert_eq!(stride, (width * 4).next_multiple_of(8));
        assert_eq!(buffer.pixels().len() * 4, stride * height);

        let inside = |x, y| x < width && y < height;
        draw(surface, frame, 0, &[ENTIRE]);
        firmware.check(|x, y| match inside(x, y) {
            true => pattern(frame, x, y),
            false => BACKGROUND,
        });

        // Only the damaged pixels change, even if the rectangle ends far outside the buffer.
        let corner = Rect {
            x: 2,
            y: 1,
            ..ENTIRE
        };
        draw(surface, frame + 1, 1, &[corner]);
        let after_corner = |x, y| match inside(x, y) {
            true if x >= 2 && y >= 1 => pattern(frame + 1, x, y),
            true => pattern(frame, x, y),
            false => BACKGROUND,
        };
        firmware.check(after_corner);

        // No damage, and damage outside the buffer.
        draw(surface, frame + 2, 1, &[]);
        let outside = [
            Rect {
                x: width as u32,
                ..ENTIRE
            },
            Rect {
                y: height as u32,
                ..ENTIRE
            },
            Rect {
                x: u32::MAX,
                y: u32::MAX,
                ..ENTIRE
            },
        ];
        draw(surface, frame + 3, 1, &outside);
        firmware.check(after_corner);

        // Pixels between two damaged rectangles don't change.
        let (right, bottom) = (width - 1, height - 1);
        let corners = [rect(0, 0, 1, 1), rect(right, bottom, 1, 1)];
        draw(surface, frame + 4, 1, &corners);
        firmware.check(|x, y| {
            if [(0, 0), (right, bottom)].contains(&(x, y)) {
                pattern(frame + 4, x, y)
            } else {
                after_corner(x, y)
            }
        });
    }
}

fn buffer_history(firmware: &mut Firmware, surface: &mut Screen) {
    let (width, height) = (21, 12);
    firmware.fill(BACKGROUND);
    surface.resize(n(width), n(height)).unwrap();
    draw(surface, 1, 0, &[ENTIRE]);
    let shows = |frame| {
        move |x, y| {
            if x < width && y < height {
                pattern(frame, x, y)
            } else {
                BACKGROUND
            }
        }
    };
    firmware.check(shows(1));

    // The buffer keeps the last frame, also if the size is set again without changing it.
    surface.resize(n(width), n(height)).unwrap();
    let mut buffer = surface.next_buffer().unwrap();
    assert_eq!(buffer.age(), 1);
    for (x, y, pixel) in buffer.pixels_iter() {
        let (red, green, blue) = pattern(1, x as usize, y as usize);
        assert_eq!(*pixel, Pixel::new_rgb(red, green, blue));
    }

    // An abandoned frame isn't shown, and leaves nothing to rely on in the buffer.
    buffer.pixels().fill(PADDING);
    firmware.check(shows(1));
    draw(surface, 2, 0, &[ENTIRE]);
    draw(surface, 3, 1, &[ENTIRE]);
    firmware.check(shows(3));
}

fn alpha_modes(firmware: &mut Firmware, surface: &mut Screen) {
    for (alpha_mode, supported) in [
        (AlphaMode::Opaque, true),
        (AlphaMode::Ignored, true),
        (AlphaMode::Premultiplied, false),
        (AlphaMode::Postmultiplied, false),
    ] {
        assert_eq!(surface.supports_alpha_mode(alpha_mode), supported);
        let result = surface.configure(n(8), n(8), alpha_mode);
        assert_eq!(result.is_ok(), supported, "{alpha_mode:?}: {result:?}");
    }

    firmware.fill(BACKGROUND);
    surface.configure(n(8), n(8), AlphaMode::Ignored).unwrap();
    let mut buffer = surface.next_buffer().unwrap();
    for (x, y, pixel) in buffer.pixels_iter() {
        *pixel = Pixel::new_rgba(200, 100, 50, (x * 8 + y) as u8);
    }
    buffer.present().unwrap();
    firmware.check(|x, y| {
        if x < 8 && y < 8 {
            (200, 100, 50)
        } else {
            BACKGROUND
        }
    });
    surface.configure(n(8), n(8), AlphaMode::Opaque).unwrap();
}

fn larger_than_the_screen(firmware: &mut Firmware, surface: &mut Screen) {
    let (width, height) = firmware.size();
    firmware.fill(BACKGROUND);
    surface.resize(n(width + 13), n(height + 11)).unwrap();
    draw(surface, 1, 0, &[ENTIRE]);
    firmware.check(|x, y| pattern(1, x, y));

    // One rectangle crosses the corner of the screen, and the other ones are beyond its edges.
    let damage = [
        rect(width - 4, height - 3, 9, 9),
        rect(width, 0, 5, 5),
        rect(0, height, 5, 5),
    ];
    draw(surface, 2, 1, &damage);
    firmware.check(|x, y| {
        let damaged = x >= width - 4 && y >= height - 3;
        pattern(if damaged { 2 } else { 1 }, x, y)
    });
}

fn fetch(firmware: &mut Firmware, surface: &mut Screen) {
    // Something else than the surface drew on the screen.
    let (width, height) = firmware.size();
    let (surface_width, surface_height) = (width + 3, height + 2);
    surface.resize(n(surface_width), n(surface_height)).unwrap();
    draw(surface, 1, 0, &[ENTIRE]);
    let mut pixels: Vec<_> = (0..width * height)
        .map(|index| {
            let (red, green, blue) = pattern(5, index % width, index / width);
            gop::BltPixel {
                red,
                green,
                blue,
                reserved: 0,
            }
        })
        .collect();
    firmware.blt(&mut pixels, gop::BLT_BUFFER_TO_VIDEO);

    let fetched = surface.fetch().unwrap();
    assert_eq!(fetched.len(), surface_width * surface_height);
    for (y, row) in fetched.chunks_exact(surface_width).enumerate() {
        for (x, pixel) in row.iter().enumerate() {
            let (red, green, blue) = if x < width && y < height {
                pattern(5, x, y)
            } else {
                (0, 0, 0)
            };
            let expected = Pixel::new_rgb(red, green, blue);
            assert_eq!(*pixel, expected, "fetched ({x}, {y})");
        }
    }
    firmware.compared += fetched.len();
    // Fetching didn't touch the buffer.
    draw(surface, 2, 1, &[ENTIRE]);
    firmware.check(|x, y| pattern(2, x, y));
}

fn mode_changes(firmware: &mut Firmware, surface: &mut Screen) {
    let sizes = firmware.sizes();
    let area = |&(_, width, height): &(u32, usize, usize)| width * height;
    let small = *sizes.iter().min_by_key(|&size| area(size)).unwrap();
    // Larger in both directions, but not so large that comparing takes long.
    let large = *sizes
        .iter()
        .filter(|&&(_, width, height)| width > small.1 && height > small.2)
        .min_by_key(|&size| area(size))
        .expect("QEMU has modes of different sizes");
    log!("modes {small:?} and {large:?}");
    let one = [rect(1, 1, 1, 1)];

    firmware.set_mode(large.0);
    surface.resize(n(large.1), n(large.2)).unwrap();
    draw(surface, 1, 0, &[ENTIRE]);
    firmware.check(|x, y| pattern(1, x, y));

    // The surface keeps its size, which is now too large. All of the frame is shown.
    firmware.set_mode(small.0);
    draw(surface, 2, 1, &one);
    firmware.check(|x, y| pattern(2, x, y));
    draw(surface, 3, 1, &one);
    firmware.check(|x, y| pattern(if (x, y) == (1, 1) { 3 } else { 2 }, x, y));

    // The mode changes while a frame is being drawn.
    let mut buffer = surface.next_buffer().unwrap();
    assert_eq!(buffer.age(), 1);
    firmware.set_mode(large.0);
    firmware.fill(BACKGROUND);
    let (red, green, blue) = pattern(4, 0, 0);
    buffer.pixels()[0] = Pixel::new_rgb(red, green, blue);
    buffer.present_with_damage(&[rect(0, 0, 1, 1)]).unwrap();
    firmware.check(|x, y| pattern(if (x, y) == (0, 0) { 4 } else { 3 }, x, y));

    // The new size of a larger screen.
    surface.resize(n(small.1), n(small.2)).unwrap();
    firmware.fill(BACKGROUND);
    draw(surface, 5, 0, &[ENTIRE]);
    firmware.check(|x, y| {
        if x < small.1 && y < small.2 {
            pattern(5, x, y)
        } else {
            BACKGROUND
        }
    });
}

fn failures(firmware: &mut Firmware, surface: &mut Screen) {
    let (width, height) = (10, 10);
    firmware.fill(BACKGROUND);
    surface.resize(n(width), n(height)).unwrap();
    draw(surface, 1, 0, &[ENTIRE]);

    // The virtual machine doesn't have 1.6 GB of memory.
    let error = surface.resize(n(20_000), n(20_000)).unwrap_err();
    assert!(
        matches!(error, SoftBufferError::PlatformError(..)),
        "{error}"
    );
    // The length of the row fits in 32 bits when it is counted in bytes, and not in bits.
    let error = surface.resize(n((1 << 27) + 1), n(1)).unwrap_err();
    assert!(
        matches!(error, SoftBufferError::SizeOutOfRange { .. }),
        "{error}"
    );

    // The previous size stays usable.
    draw(surface, 2, 1, &[ENTIRE]);
    firmware.check(|x, y| {
        if x < width && y < height {
            pattern(2, x, y)
        } else {
            BACKGROUND
        }
    });
}

static BLT_CALLS: AtomicUsize = AtomicUsize::new(0);
static BLT_FAILS: AtomicUsize = AtomicUsize::new(0);

/// A `Blt` that counts how often it is called, and fails for the next `BLT_FAILS` calls.
unsafe extern "efiapi" fn fake_blt(
    _: *mut gop::Protocol,
    _: *mut gop::BltPixel,
    _: gop::BltOperation,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> efi::Status {
    BLT_CALLS.fetch_add(1, Relaxed);
    match BLT_FAILS.load(Relaxed) {
        0 => efi::Status::SUCCESS,
        fails => {
            BLT_FAILS.store(fails - 1, Relaxed);
            efi::Status::DEVICE_ERROR
        }
    }
}

fn wrap(protocol: &mut gop::Protocol) -> UefiGraphicsOutput {
    // SAFETY: Each caller keeps the protocol for longer than the surface.
    unsafe { UefiGraphicsOutput::new(NonNull::from(protocol).cast::<c_void>()) }
}

/// Errors of the firmware, which OVMF's own screen can't be made to return.
fn firmware_errors(fake: &mut gop::Protocol) {
    let mut surface = Surface::from_uefi_graphics_output(wrap(fake)).unwrap();
    surface.resize(n(4), n(4)).unwrap();
    draw(&mut surface, 1, 0, &[ENTIRE]);
    draw(&mut surface, 2, 1, &[ENTIRE]);
    assert_eq!(BLT_CALLS.load(Relaxed), 2);

    BLT_FAILS.store(1, Relaxed);
    let mut buffer = surface.next_buffer().unwrap();
    buffer.pixels().fill(PADDING);
    let error = buffer.present().unwrap_err();
    assert!(
        matches!(error, SoftBufferError::PlatformError(..)),
        "{error}"
    );
    log!("expected error: {error}");
    draw(&mut surface, 3, 0, &[ENTIRE]);

    BLT_FAILS.store(1, Relaxed);
    surface.fetch().unwrap_err();
    drop(surface);

    // A screen without a mode.
    let mode = std::mem::replace(&mut fake.mode, null_mut());
    let mut surface = Surface::from_uefi_graphics_output(wrap(fake)).unwrap();
    surface.resize(n(4), n(4)).unwrap();
    let calls = BLT_CALLS.load(Relaxed);
    let mut buffer = surface.next_buffer().unwrap();
    buffer.pixels().fill(PADDING);
    buffer.present().unwrap_err();
    surface.fetch().unwrap_err();
    assert_eq!(BLT_CALLS.load(Relaxed), calls);
    drop(surface);
    fake.mode = mode;
}

/// Until `raw-window-handle` has a type for it, a screen can't be given to `Surface::new`.
fn handles(screen: UefiGraphicsOutput) {
    let context = Context::new(screen).unwrap();
    let error = Surface::new(&context, screen).unwrap_err();
    let not_supported = raw_window_handle::HandleError::NotSupported;
    match error {
        SoftBufferError::RawWindowHandle(error) => {
            assert_eq!(error.to_string(), not_supported.to_string());
        }
        error => panic!("{error}"),
    }
}

/// Leave the firmware's services, after which nothing may call it, and drop a surface.
fn drop_after_exit(handle: efi::Handle, fake: &mut gop::Protocol) {
    let mut surface = Surface::from_uefi_graphics_output(wrap(fake)).unwrap();
    surface.resize(n(4), n(4)).unwrap();
    draw(&mut surface, 1, 0, &[ENTIRE]);
    let calls = BLT_CALLS.load(Relaxed);

    let services = SERVICES.load(Relaxed);
    let mut map = vec![0u64; 8192];
    // The memory map must be current, so nothing may be allocated between these calls.
    // SAFETY: Boot services are active, and the pointers are valid for writes.
    let status = unsafe {
        let mut length = map.len() * 8;
        let (mut key, mut descriptor, mut version) = (0, 0, 0);
        let status = ((*services).get_memory_map)(
            &mut length,
            map.as_mut_ptr().cast(),
            &mut key,
            &mut descriptor,
            &mut version,
        );
        if status == efi::Status::SUCCESS {
            ((*services).exit_boot_services)(handle, key)
        } else {
            status
        }
    };
    assert_eq!(status, efi::Status::SUCCESS);
    SERVICES.store(null_mut(), Relaxed);

    drop(surface);
    assert_eq!(BLT_CALLS.load(Relaxed), calls);
}

#[no_mangle]
unsafe extern "efiapi" fn efi_main(
    handle: efi::Handle,
    table: *mut efi::SystemTable,
) -> efi::Status {
    // SAFETY: OVMF supplies a system table before ExitBootServices.
    let services = unsafe { (*table).boot_services };
    SERVICES.store(services, Relaxed);
    std::panic::set_hook(Box::new(|info| {
        log!("{info}");
        exit(17)
    }));

    let mut raw = null_mut();
    let mut guid = gop::PROTOCOL_GUID;
    // SAFETY: The boot services table is valid throughout this EFI application.
    let status = unsafe { ((*services).locate_protocol)(&mut guid, null_mut(), &mut raw) };
    assert_eq!(status, efi::Status::SUCCESS);
    // SAFETY: LocateProtocol returned an active GOP instance owned by the firmware. It is only used
    // until `drop_after_exit` leaves boot services.
    let screen = unsafe { UefiGraphicsOutput::new(NonNull::new(raw).unwrap()) };
    let mut firmware = Firmware {
        screen: raw.cast(),
        compared: 0,
    };
    let info = firmware.info();
    log!(
        "GOP {}x{} pitch {} pixels, format {}",
        info.horizontal_resolution,
        info.vertical_resolution,
        info.pixels_per_scan_line,
        info.pixel_format,
    );

    handles(screen);
    let mut surface = Surface::from_uefi_graphics_output(screen).unwrap();
    assert_eq!(*surface.window(), screen);
    frames_and_damage(&mut firmware, &mut surface);
    buffer_history(&mut firmware, &mut surface);
    alpha_modes(&mut firmware, &mut surface);
    larger_than_the_screen(&mut firmware, &mut surface);
    fetch(&mut firmware, &mut surface);
    mode_changes(&mut firmware, &mut surface);
    failures(&mut firmware, &mut surface);

    // Dropping the surface leaves the screen as it is.
    firmware.fill(BACKGROUND);
    drop(surface);
    firmware.check(|_, _| BACKGROUND);

    // SAFETY: The protocol is active. The copy only refers to the mode, which stays as it is.
    let mut fake = gop::Protocol {
        blt: fake_blt,
        ..unsafe { std::ptr::read(firmware.screen) }
    };
    firmware_errors(&mut fake);
    let compared = firmware.compared;
    drop_after_exit(handle, &mut fake);

    log!("SOFTBUTTER_GOP_PASS {compared} RGB comparisons");
    exit(16)
}
