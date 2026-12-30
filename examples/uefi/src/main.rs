//! A UEFI application that fills the screen. Escape exits, and other keys change the colors.
#![no_main]

use std::error::Error;
use std::num::NonZeroU32;
use std::ptr::NonNull;

use softbutter::{Pixel, SoftBufferError, Surface, UefiGraphicsOutput};
use uefi::boot::{self, OpenProtocolAttributes, OpenProtocolParams};
use uefi::proto::console::gop::GraphicsOutput;
use uefi::proto::console::text::{Key, ScanCode};
use uefi::Status;

fn redraw(
    surface: &mut Surface<UefiGraphicsOutput, UefiGraphicsOutput>,
    frame: u32,
) -> Result<(), SoftBufferError> {
    let mut buffer = surface.next_buffer()?;
    for (x, y, pixel) in buffer.pixels_iter() {
        let red = (x + frame * 40) & 0xff;
        let green = (y + frame * 80) & 0xff;
        let blue = (x ^ y) & 0xff;
        *pixel = Pixel::new_rgb(red as u8, green as u8, blue as u8);
    }
    buffer.present()
}

fn run() -> Result<(), Box<dyn Error>> {
    let params = OpenProtocolParams {
        handle: boot::get_handle_for_protocol::<GraphicsOutput>()?,
        agent: boot::image_handle(),
        controller: None,
    };
    // Opening the protocol exclusively would take the screen away from the firmware's console, which
    // doesn't get it back when the application exits.
    // SAFETY: The screen isn't removed while this application runs.
    let mut gop = unsafe {
        boot::open_protocol::<GraphicsOutput>(params, OpenProtocolAttributes::GetProtocol)
    }?;
    let (width, height) = gop.current_mode_info().resolution();
    let width = NonZeroU32::new(width.try_into()?).ok_or("the screen has no width")?;
    let height = NonZeroU32::new(height.try_into()?).ok_or("the screen has no height")?;

    let protocol = NonNull::from(gop.get_mut().ok_or("the screen has no interface")?);
    // SAFETY: `gop` keeps the protocol open for longer than the surface exists, and the application
    // doesn't exit boot services.
    let screen = unsafe { UefiGraphicsOutput::new(protocol.cast()) };
    let mut surface = Surface::from_uefi_graphics_output(screen)?;
    surface.resize(width, height)?;

    let key_pressed = uefi::system::with_stdin(|input| input.wait_for_key_event())?;
    for frame in 0.. {
        redraw(&mut surface, frame)?;
        // SAFETY: The event is only used here, so it isn't closed while waiting for it.
        boot::wait_for_event(&[unsafe { key_pressed.unsafe_clone() }])
            .map_err(|error| error.to_err_without_payload())?;
        let key = uefi::system::with_stdin(|input| input.read_key())?;
        if key == Some(Key::Special(ScanCode::ESCAPE)) {
            break;
        }
    }
    Ok(())
}

#[uefi::entry]
fn main() -> Status {
    match run() {
        Ok(()) => Status::SUCCESS,
        Err(error) => {
            uefi::println!("{error}");
            Status::ABORTED
        }
    }
}
