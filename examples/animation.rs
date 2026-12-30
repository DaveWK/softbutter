use softbutter::{Context, Pixel};
use std::f64::consts::TAU;
use std::num::NonZeroU32;
use std::time::Duration;
use web_time::Instant;
use winit::event::{KeyEvent, WindowEvent};
use winit::event_loop::{ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};

mod util;

fn main() {
    util::setup();

    let event_loop = EventLoop::new().unwrap();
    let start = Instant::now();

    let context = Context::new(event_loop.owned_display_handle()).unwrap();

    let app = util::WinitAppBuilder::with_init(
        |event_loop| {
            let window = util::make_window(event_loop, |w| w);

            (window, Instant::now(), Vec::new())
        },
        move |_elwft, (window, _, _)| util::make_surface(&context, window),
    )
    .with_event_handler(move |state, surface, window_id, event, elwt| {
        let (window, _, columns) = state;
        if window_id != window.id() {
            return;
        }

        match event {
            WindowEvent::Resized(size) => {
                let Some(surface) = surface else {
                    tracing::error!("Resized fired before Resumed or after Suspended");
                    return;
                };

                if let (Some(width), Some(height)) =
                    (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
                {
                    surface.resize(width, height).unwrap();
                }
            }
            WindowEvent::RedrawRequested => {
                let Some(surface) = surface else {
                    tracing::error!("RedrawRequested fired before Resumed or after Suspended");
                    return;
                };

                let phase = start.elapsed().as_secs_f64().fract() * TAU;
                let mut buffer = surface.next_buffer().unwrap();
                let width = buffer.width().get();
                let height = buffer.height().get();
                let channel = |v: f64| ((v * 0.5 + 0.5) * 255.0).round() as u8;
                columns.clear();
                columns
                    .extend((0..width).map(|x| channel((x as f64 / width as f64 + phase).sin())));
                for (y, row) in buffer.pixel_rows().enumerate() {
                    let y = y as f64 / height as f64;
                    let r = channel((y + phase).sin());
                    let b = channel((y - phase).cos());
                    for (pixel, &g) in row.iter_mut().zip(columns.iter()) {
                        *pixel = Pixel::new_rgb(r, g, b);
                    }
                }
                buffer.present().unwrap();
            }
            WindowEvent::CloseRequested
            | WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        logical_key: Key::Named(NamedKey::Escape),
                        ..
                    },
                ..
            } => {
                elwt.exit();
            }
            _ => {}
        }
    })
    .with_about_to_wait_handler(|(window, next, _), surface, el| {
        if surface.is_none() {
            el.set_control_flow(ControlFlow::Wait);
            return;
        }
        let now = Instant::now();
        if now >= *next {
            window.request_redraw();
            *next = now + Duration::from_secs_f64(1.0 / 60.0);
        }
        el.set_control_flow(ControlFlow::WaitUntil(*next));
    });

    util::run_app(event_loop, app);
}
