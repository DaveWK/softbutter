//! QEMU-only test of the shared pixel layout and clipping code against UEFI GOP.
//! This guest does not implement a Softbutter window backend.
#![no_std]
#![no_main]

#[path = "../../src/pixel.rs"]
mod pixel;
#[path = "../../src/rect.rs"]
mod rect;

use core::fmt::{self, Write};
use core::num::NonZeroU32;
use pixel::Pixel;
use r_efi::{efi, protocols::graphics_output as gop};
use rect::Rect;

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

fn exit(code: u32) -> ! {
    // SAFETY: The guest test device accepts a 32-bit exit code on port 0xf4.
    unsafe { core::arch::asm!("out dx, eax", in("dx") 0xf4u16, in("eax") code) };
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    let _ = writeln!(DebugPort, "{info}");
    exit(17)
}

#[no_mangle]
unsafe extern "efiapi" fn efi_main(_: efi::Handle, table: *mut efi::SystemTable) -> efi::Status {
    // SAFETY: OVMF supplies a system table before ExitBootServices.
    let services = unsafe { (*table).boot_services };
    let mut raw = core::ptr::null_mut();
    let mut guid = gop::PROTOCOL_GUID;
    // SAFETY: The boot services table is valid throughout this EFI application.
    let status =
        unsafe { ((*services).locate_protocol)(&mut guid, core::ptr::null_mut(), &mut raw) };
    assert_eq!(status, efi::Status::SUCCESS);
    let screen = raw.cast::<gop::Protocol>();
    assert!(!screen.is_null());
    // SAFETY: LocateProtocol returned an active GOP instance owned by the firmware.
    let blt = unsafe { (*screen).blt };
    let mode = unsafe { *(*(*screen).mode).info };
    let _ = writeln!(
        DebugPort,
        "GOP {}x{} pitch {} pixels",
        mode.horizontal_resolution, mode.vertical_resolution, mode.pixels_per_scan_line
    );
    // Odd width and two non-visible pixels at the end of each row.
    const W: usize = 7;
    const H: usize = 5;
    const PITCH: usize = 9;
    let n = |v| NonZeroU32::new(v).unwrap();
    let entire = Rect {
        x: 0,
        y: 0,
        width: NonZeroU32::MAX,
        height: NonZeroU32::MAX,
    };
    let mut source = [Pixel::new_bgra(255, 0, 255, 255); PITCH * H];
    let mut observed = [gop::BltPixel {
        red: 0,
        green: 0,
        blue: 0,
        reserved: 0,
    }; W * H];
    for (pass, damage) in [
        entire,
        Rect {
            x: 5,
            y: 3,
            ..entire
        },
        Rect {
            x: 7,
            y: 0,
            ..entire
        },
    ]
    .into_iter()
    .enumerate()
    {
        for y in 0..H {
            for x in 0..W {
                source[y * PITCH + x] = match pass {
                    0 => Pixel::new_rgb(x as u8 * 20, y as u8 * 30, 133),
                    1 => Pixel::new_bgr(2, 55, 240),
                    _ => Pixel::new_rgb(0, 0, 0),
                };
            }
        }
        if let Some(r) = rect::clamp_rect(damage, n(W as u32), n(H as u32)) {
            let (x, y) = (r.x as usize, r.y as usize);
            // SAFETY: Pixel is BGRA on x86_64 UEFI. GOP ignores the fourth byte.
            // The clipped source fits the padded buffer and the destination fits the mode.
            assert!(mode.horizontal_resolution >= 100 + W as u32);
            assert!(mode.vertical_resolution >= 100 + H as u32);
            assert!(x + r.width.get() as usize <= W && y + r.height.get() as usize <= H);
            assert_eq!(
                core::mem::size_of::<Pixel>(),
                core::mem::size_of::<gop::BltPixel>()
            );
            assert_eq!(
                unsafe {
                    blt(
                        screen,
                        source.as_mut_ptr().cast(),
                        gop::BLT_BUFFER_TO_VIDEO,
                        x,
                        y,
                        100 + x,
                        100 + y,
                        r.width.get() as usize,
                        r.height.get() as usize,
                        PITCH * 4,
                    )
                },
                efi::Status::SUCCESS
            );
        }
        // SAFETY: The readback buffer has W * H pixels and no row padding.
        assert_eq!(
            unsafe {
                blt(
                    screen,
                    observed.as_mut_ptr(),
                    gop::BLT_VIDEO_TO_BLT_BUFFER,
                    100,
                    100,
                    0,
                    0,
                    W,
                    H,
                    W * 4,
                )
            },
            efi::Status::SUCCESS
        );
        for y in 0..H {
            for x in 0..W {
                let got = observed[y * W + x];
                let expected = if pass > 0 && x >= 5 && y >= 3 {
                    (240, 55, 2)
                } else {
                    (x as u8 * 20, y as u8 * 30, 133)
                };
                assert_eq!(
                    (got.red, got.green, got.blue),
                    expected,
                    "pass {pass} ({x},{y})"
                );
            }
        }
    }
    let _ = writeln!(DebugPort, "SOFTBUTTER_GOP_PASS 105 RGB comparisons");
    exit(16)
}
