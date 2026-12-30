//! Example of using softbutter with drm-rs.

mod util;

#[cfg(all(
    feature = "kms",
    not(any(
        target_os = "android",
        target_vendor = "apple",
        target_os = "redox",
        target_family = "wasm",
        target_os = "windows"
    ))
))]
mod imple {
    use drm::control::{connector, Device as CtrlDevice, Event, PlaneType};
    use drm::Device;

    use raw_window_handle::{DisplayHandle, DrmDisplayHandle, DrmWindowHandle, WindowHandle};
    use softbutter::{Context, Pixel, Surface};

    use std::num::NonZeroU32;
    use std::os::unix::io::{AsFd, AsRawFd, BorrowedFd};
    use std::path::Path;
    use std::time::{Duration, Instant};

    pub(super) fn entry() -> Result<(), Box<dyn std::error::Error>> {
        // Open a new device.
        let device = Card::find()?;

        // Create the softbutter context.
        let context = unsafe {
            Context::new(DisplayHandle::borrow_raw({
                let handle = DrmDisplayHandle::new(device.as_fd().as_raw_fd());
                handle.into()
            }))
        }?;

        // Get the DRM handles.
        let handles = device.resource_handles()?;

        // This example flips an existing scanout. It does not set a mode.
        device.set_client_capability(drm::ClientCapability::UniversalPlanes, true)?;
        let planes = device.plane_handles()?;
        let (crtc, mode, plane) = handles
            .connectors()
            .iter()
            .find_map(|&handle| {
                let output = device.get_connector(handle, false).ok()?;
                if output.state() != connector::State::Connected {
                    return None;
                }
                let encoder = device.get_encoder(output.current_encoder()?).ok()?;
                let crtc = device.get_crtc(encoder.crtc()?).ok()?;
                let mode = crtc.mode()?;
                let plane = planes.iter().copied().find(|&plane| {
                    if !device
                        .get_plane(plane)
                        .is_ok_and(|p| p.crtc() == Some(crtc.handle()))
                    {
                        return false;
                    }
                    device.get_properties(plane).is_ok_and(|props| {
                        let (ids, values) = props.as_props_and_values();
                        ids.iter().zip(values).any(|(&id, &value)| {
                            value == PlaneType::Primary as u64
                                && device
                                    .get_property(id)
                                    .is_ok_and(|prop| prop.name().to_bytes() == b"type")
                        })
                    })
                })?;
                Some((crtc, mode, plane))
            })
            .ok_or("No active output with a primary plane")?;

        // Create the surface on top of this plane.
        // Note: This requires DRM master on DRM/KMS.
        let mut surface = unsafe {
            Surface::new(
                &context,
                WindowHandle::borrow_raw({
                    let handle = DrmWindowHandle::new(plane.into());
                    handle.into()
                }),
            )
        }?;

        // Resize the surface.
        let (width, height) = mode.size();
        surface.resize(
            NonZeroU32::new(width as u32).unwrap(),
            NonZeroU32::new(height as u32).unwrap(),
        )?;

        // Start drawing to it.
        let start = Instant::now();
        let mut tick = 0;
        while Instant::now().duration_since(start) < Duration::from_secs(2) {
            tick += 1;
            tracing::info!("Drawing tick {tick}");

            // Start drawing.
            let mut buffer = surface.next_buffer()?;
            draw_to_buffer(buffer.pixels(), tick);
            buffer.present()?;

            // Wait for the page flip to happen.
            loop {
                rustix::event::poll(
                    &mut [rustix::event::PollFd::new(
                        &device,
                        rustix::event::PollFlags::IN,
                    )],
                    None,
                )?;

                if device.receive_events()?.any(
                    |event| matches!(event, Event::PageFlip(flip) if flip.crtc == crtc.handle()),
                ) {
                    break;
                }
            }
        }

        Ok(())
    }

    fn draw_to_buffer(buf: &mut [Pixel], tick: usize) {
        let scale = colorous::SINEBOW;
        let mut i = (tick as f64) / 20.0;
        while i > 1.0 {
            i -= 1.0;
        }

        let color = scale.eval_continuous(i);
        buf.fill(Pixel::new_rgb(color.r, color.g, color.b));
    }

    struct Card(std::fs::File);

    impl Card {
        fn find() -> Result<Card, Box<dyn std::error::Error>> {
            for i in 0..10 {
                let path = format!("/dev/dri/card{i}");
                // Card enumeration may not start at zero, allow failures while opening
                let Ok(device) = Card::open(path) else {
                    continue;
                };

                // Only use it if it has connectors.
                let Ok(handles) = device.resource_handles() else {
                    continue;
                };

                if handles
                    .connectors
                    .iter()
                    .filter_map(|c| device.get_connector(*c, false).ok())
                    .any(|c| c.state() == connector::State::Connected)
                {
                    return Ok(device);
                }
            }

            Err("No DRM device found".into())
        }

        fn open(path: impl AsRef<Path>) -> Result<Card, Box<dyn std::error::Error>> {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)?;
            Ok(Card(file))
        }
    }

    impl AsFd for Card {
        fn as_fd(&self) -> BorrowedFd<'_> {
            self.0.as_fd()
        }
    }

    impl Device for Card {}
    impl CtrlDevice for Card {}
}

#[cfg(not(all(
    feature = "kms",
    not(any(
        target_os = "android",
        target_vendor = "apple",
        target_os = "redox",
        target_family = "wasm",
        target_os = "windows"
    ))
)))]
mod imple {
    pub(super) fn entry() -> Result<(), Box<dyn std::error::Error>> {
        panic!("This example requires the `kms` feature.")
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    util::setup();

    imple::entry()
}
