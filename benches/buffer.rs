#![allow(deprecated)] // TODO

#[cfg(not(any(
    target_family = "wasm",
    all(target_vendor = "apple", not(target_os = "macos")),
    target_os = "redox"
)))]
fn buffer(c: &mut criterion::Criterion) {
    use softbutter::{Context, Pixel, Surface};
    use std::hint::black_box;
    use std::num::NonZeroU32;
    use winit::event_loop::ControlFlow;
    use winit::platform::run_on_demand::EventLoopExtRunOnDemand;

    let mut evl = winit::event_loop::EventLoop::new().unwrap();
    let context = Context::new(evl.owned_display_handle()).unwrap();
    let size = winit::dpi::PhysicalSize::new(800u32, 600u32);
    let window = evl
        .create_window(
            winit::window::Window::default_attributes()
                .with_inner_size(size)
                .with_visible(false),
        )
        .unwrap();

    // Keep the event loop pumping between submissions so that compositor
    // releases are delivered. Exclude pacing and pixel writes from the samples.
    if std::env::var_os("SOFTBUTTER_BENCH_PRESENT").is_some() {
        use std::time::{Duration, Instant};
        use winit::event::Event;
        tracing_subscriber::fmt().init();
        let mut surface = Surface::new(&context, &window).unwrap();
        surface
            .resize(
                size.width.try_into().unwrap(),
                size.height.try_into().unwrap(),
            )
            .unwrap();
        window.set_visible(true);
        let mut next = Instant::now();
        let mut times = [Vec::new(), Vec::new()];
        let mut frame = 0;
        evl.run_on_demand(|ev, elwt| {
            if !matches!(ev, Event::AboutToWait) || Instant::now() < next {
                return;
            }
            let start = Instant::now();
            let mut buffer = surface.next_buffer().unwrap();
            let acquire = start.elapsed();
            if buffer.age() == 0 {
                buffer.pixels().fill(Pixel::new_rgb(0, 0, 0));
            }
            let side = NonZeroU32::new(32).unwrap();
            let color = Pixel::new_rgb(frame as u8, 0, 0);
            for row in buffer.pixel_rows().take(32) {
                row[..32].fill(color);
            }
            let start = Instant::now();
            if frame < 10 || frame % 2 == 0 {
                buffer.present().unwrap();
            } else {
                buffer
                    .present_with_damage(&[softbutter::Rect {
                        x: 0,
                        y: 0,
                        width: side,
                        height: side,
                    }])
                    .unwrap();
            }
            if frame >= 10 {
                times[frame % 2].push(acquire + start.elapsed());
            }
            frame += 1;
            if frame == 130 {
                elwt.exit();
            }
            next = Instant::now() + Duration::from_secs_f64(1.0 / 60.0);
            elwt.set_control_flow(ControlFlow::WaitUntil(next));
        })
        .unwrap();
        for (name, mut samples) in ["full", "32x32"].into_iter().zip(times) {
            samples.sort_unstable();
            tracing::info!(
                "800x600 {name} median acquisition + submission over 60 frames = {:?}",
                samples[30]
            );
        }
        return;
    }

    evl.run_on_demand(move |ev, elwt| {
        elwt.set_control_flow(ControlFlow::Poll);

        if let winit::event::Event::AboutToWait = ev {
            elwt.exit();

            let mut surface = Surface::new(&context, &window).unwrap();

            surface
                .resize(
                    NonZeroU32::new(size.width).unwrap(),
                    NonZeroU32::new(size.height).unwrap(),
                )
                .unwrap();

            c.bench_function("next_buffer()", |b| {
                b.iter(|| {
                    black_box(surface.next_buffer().unwrap());
                });
            });

            c.bench_function("pixels()", |b| {
                let mut buffer = surface.next_buffer().unwrap();
                b.iter(|| {
                    let pixels: &mut [Pixel] = buffer.pixels();
                    black_box(pixels);
                });
            });

            c.bench_function("fill pixels", |b| {
                let mut buffer = surface.next_buffer().unwrap();
                b.iter(|| {
                    let buffer = black_box(&mut buffer);
                    buffer.pixels().fill(Pixel::default());
                });
            });

            c.bench_function("render pixel_rows", |b| {
                let mut buffer = surface.next_buffer().unwrap();
                b.iter(|| {
                    let buffer = black_box(&mut buffer);
                    let width = buffer.width().get() as usize;
                    for (y, row) in buffer.pixel_rows().enumerate() {
                        for (x, pixel) in row[..width].iter_mut().enumerate() {
                            let v = (x ^ y) as u8;
                            *pixel = Pixel::new_rgb(v, v & 0x7f, v & 0x3f);
                        }
                    }
                });
            });

            c.bench_function("render pixels_iter", |b| {
                let mut buffer = surface.next_buffer().unwrap();
                b.iter(|| {
                    let buffer = black_box(&mut buffer);
                    for (x, y, pixel) in buffer.pixels_iter() {
                        let v = (x ^ y) as u8;
                        *pixel = Pixel::new_rgb(v, v & 0x7f, v & 0x3f);
                    }
                });
            });
        }
    })
    .unwrap();
}

#[cfg(not(any(
    target_family = "wasm",
    all(target_vendor = "apple", not(target_os = "macos")),
    target_os = "redox"
)))]
criterion::criterion_group!(benches, buffer);

#[cfg(not(any(
    target_family = "wasm",
    all(target_vendor = "apple", not(target_os = "macos")),
    target_os = "redox"
)))]
criterion::criterion_main!(benches);

#[cfg(any(
    target_family = "wasm",
    all(target_vendor = "apple", not(target_os = "macos")),
    target_os = "redox"
))]
fn main() {
    panic!("unsupported on WASM, iOS and Redox");
}
