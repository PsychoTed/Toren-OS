// SPDX-License-Identifier: MIT OR Apache-2.0

use std::{io, time::Instant};

use sdl2::{
    event::{Event, WindowEvent},
    keyboard::{Keycode, Mod},
    mouse::MouseButton,
    pixels::PixelFormatEnum,
    render::{Texture, WindowCanvas},
};
use toren_gui::{
    Action, CloseDecision, Demo, FrameId, Key, Locale, Message, Size, Theme, WindowControl,
    WindowTitle, headless::Headless,
};

const WIDTH: u32 = 192;
const HEIGHT: u32 = 80;

fn main() -> io::Result<()> {
    let locale = match std::env::args().nth(1).as_deref() {
        None => Locale::English,
        Some("--sv") => Locale::Swedish,
        Some(_) => return Err(host_error("usage: toren-gui-linux [--sv]")),
    };
    let sdl = sdl2::init().map_err(host_error)?;
    let video = sdl.video().map_err(host_error)?;
    let window = video
        .window(
            WindowTitle::new(Message::WindowTitle.text(locale)).as_str(),
            WIDTH,
            HEIGHT,
        )
        .position_centered()
        .build()
        .map_err(host_error)?;
    let mut canvas = window
        .into_canvas()
        .software()
        .build()
        .map_err(host_error)?;
    let creator = canvas.texture_creator();
    let mut texture = creator
        .create_texture_streaming(PixelFormatEnum::RGBA32, WIDTH, HEIGHT)
        .map_err(host_error)?;

    let mut demo = Demo::new(locale, Theme::default());
    let mut surface = Headless::new(Size {
        width: WIDTH as usize,
        height: HEIGHT as usize,
    })
    .map_err(gui_error)?;
    let mut events = sdl.event_pump().map_err(host_error)?;
    let started = Instant::now();
    loop {
        redraw(&mut demo, &mut surface, &mut canvas, &mut texture, started)?;
        if !handle(events.wait_event(), &mut demo, &mut surface, |action| {
            println!("{action:?}");
        }) {
            return Ok(());
        }
    }
}

fn handle(
    event: Event,
    demo: &mut Demo,
    surface: &mut Headless,
    mut on_action: impl FnMut(Action),
) -> bool {
    match event {
        Event::Quit { .. } => return false,
        Event::Window {
            win_event: WindowEvent::Close,
            ..
        } => {
            if let Ok(toren_gui::Event::CloseRequested { serial }) = surface.request_close()
                && let Ok(Some(event)) = surface.answer_close(serial, CloseDecision::Close)
            {
                demo.surface_event(surface.generation(), event);
                return false;
            }
        }
        Event::Window {
            win_event: WindowEvent::Hidden | WindowEvent::Minimized,
            ..
        } => {
            surface.set_visible(false);
            demo.surface_event(surface.generation(), toren_gui::Event::Hidden);
        }
        Event::Window {
            win_event: WindowEvent::FocusLost,
            ..
        } => demo.cancel_pointer(),
        Event::MouseButtonDown {
            mouse_btn: MouseButton::Left,
            x,
            y,
            ..
        } if surface.draw_next().is_some() => {
            if let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) {
                demo.pointer_down(x, y);
            } else {
                demo.cancel_pointer();
            }
        }
        Event::MouseButtonUp {
            mouse_btn: MouseButton::Left,
            x,
            y,
            ..
        } => {
            if let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) {
                if let Some(action) = demo.pointer_up(x, y) {
                    on_action(action);
                }
            } else {
                demo.cancel_pointer();
            }
        }
        Event::Window {
            win_event: WindowEvent::Shown | WindowEvent::Restored,
            ..
        } => {
            surface.set_visible(true);
            demo.invalidate();
        }
        Event::Window {
            win_event: WindowEvent::Exposed,
            ..
        } => demo.invalidate(),
        Event::KeyDown {
            keycode: Some(code),
            keymod,
            repeat: false,
            ..
        } => {
            if let Some(key) = translate_key(code, keymod)
                && let Some(action) = demo.key(key)
            {
                on_action(action);
            }
        }
        _ => {}
    }
    true
}

fn translate_key(code: Keycode, modifiers: Mod) -> Option<Key> {
    match code {
        Keycode::Tab if modifiers.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD) => {
            Some(Key::ShiftTab)
        }
        Keycode::Tab => Some(Key::Tab),
        Keycode::Return | Keycode::KpEnter => Some(Key::Enter),
        Keycode::Space => Some(Key::Space),
        _ => None,
    }
}

fn redraw(
    demo: &mut Demo,
    surface: &mut Headless,
    canvas: &mut WindowCanvas,
    texture: &mut Texture<'_>,
    started: Instant,
) -> io::Result<bool> {
    if let Some(event) = surface.draw_next() {
        demo.surface_event(surface.generation(), event);
    }
    let Some(frame) = demo.draw_scheduled(surface).map_err(gui_error)? else {
        return Ok(false);
    };
    surface.signal_acquire(frame).map_err(gui_error)?;
    let outcome = present_frame(surface, frame, canvas, texture, started, |_| Ok(()));
    match &outcome {
        Ok(Some(event)) => demo.surface_event(surface.generation(), *event),
        Ok(None) | Err(_) => {
            demo.surface_event(
                surface.generation(),
                surface.discard(frame).map_err(gui_error)?,
            );
        }
    }
    demo.surface_event(
        surface.generation(),
        surface.release(frame).map_err(gui_error)?,
    );
    outcome.map(|event| event.is_some())
}

fn present_frame(
    surface: &mut Headless,
    frame: FrameId,
    canvas: &mut WindowCanvas,
    texture: &mut Texture<'_>,
    started: Instant,
    before_present: impl FnOnce(&mut WindowCanvas) -> io::Result<()>,
) -> io::Result<Option<toren_gui::Event>> {
    if surface.draw_next().is_none() {
        return surface.present(frame, 0).map_err(gui_error);
    }
    let Ok(pixels) = surface.pixels(frame) else {
        return surface.present(frame, 0).map_err(gui_error);
    };
    upload_frame(canvas, texture, pixels).map_err(host_error)?;
    before_present(canvas)?;
    canvas.present();
    let elapsed = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
    surface.present(frame, elapsed).map_err(gui_error)
}

fn upload_frame(
    canvas: &mut WindowCanvas,
    texture: &mut Texture<'_>,
    pixels: &[[u8; 4]],
) -> Result<(), String> {
    let width = WIDTH as usize;
    texture
        .with_lock(None, |bytes, pitch| {
            for (row, pixels) in bytes
                .chunks_exact_mut(pitch)
                .zip(pixels.chunks_exact(width))
            {
                row[..width * 4].copy_from_slice(pixels.as_flattened());
            }
        })
        .and_then(|()| canvas.copy(texture, None, None))
}

fn host_error(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

fn gui_error(error: toren_gui::Error) -> io::Error {
    io::Error::other(format!("{error:?}"))
}

#[cfg(test)]
#[path = "../../tests/support/lifecycle.rs"]
mod lifecycle;

#[cfg(test)]
mod tests {
    use super::*;

    struct SdlDriver<'a> {
        video: &'a sdl2::VideoSubsystem,
        canvas: Option<WindowCanvas>,
        surface: Headless,
        displayed: Option<Vec<[u8; 4]>>,
    }

    impl SdlDriver<'_> {
        fn create_canvas(&self) -> WindowCanvas {
            self.video
                .window("Toren lifecycle test", WIDTH, HEIGHT)
                .build()
                .unwrap()
                .into_canvas()
                .software()
                .build()
                .unwrap()
        }
    }

    impl lifecycle::Driver for SdlDriver<'_> {
        fn surface(&mut self) -> &mut Headless {
            &mut self.surface
        }

        fn present(&mut self, frame: toren_gui::FrameId) -> Option<toren_gui::Event> {
            let canvas = self.canvas.as_mut().unwrap();
            let creator = canvas.texture_creator();
            let mut texture = creator
                .create_texture_streaming(PixelFormatEnum::RGBA32, WIDTH, HEIGHT)
                .unwrap();
            present_frame(
                &mut self.surface,
                frame,
                canvas,
                &mut texture,
                Instant::now(),
                |canvas| {
                    // SDL invalidates the back buffer after present.
                    self.displayed = Some(
                        canvas
                            .read_pixels(None, PixelFormatEnum::RGBA32)
                            .map_err(host_error)?
                            .as_chunks::<4>()
                            .0
                            .to_vec(),
                    );
                    Ok(())
                },
            )
            .unwrap()
        }

        fn displayed(&self) -> Option<&[[u8; 4]]> {
            self.displayed.as_deref()
        }

        fn disconnect(&mut self) -> toren_gui::Event {
            self.canvas = None;
            self.displayed = None;
            self.surface.disconnect().unwrap()
        }

        fn reconnect(&mut self) -> toren_gui::Event {
            self.canvas = Some(self.create_canvas());
            self.surface.reconnect().unwrap()
        }
    }

    #[test]
    fn window_renders_focus_and_resumes_after_hiding() -> io::Result<()> {
        let sdl = sdl2::init().map_err(host_error)?;
        let video = sdl.video().map_err(host_error)?;
        let window = video
            .window("Toren GUI test", WIDTH, HEIGHT)
            .build()
            .map_err(host_error)?;
        let window_id = window.id();
        let mut canvas = window
            .into_canvas()
            .software()
            .build()
            .map_err(host_error)?;
        let creator = canvas.texture_creator();
        let mut texture = creator
            .create_texture_streaming(PixelFormatEnum::RGBA32, WIDTH, HEIGHT)
            .map_err(host_error)?;
        let mut demo = Demo::new(Locale::English, Theme::default());
        let mut surface = Headless::new(Size {
            width: WIDTH as usize,
            height: HEIGHT as usize,
        })
        .map_err(gui_error)?;
        let started = Instant::now();
        let event_queue = sdl.event().map_err(host_error)?;
        let mut events = sdl.event_pump().map_err(host_error)?;
        let mut actions = Vec::new();
        let key = |code, modifiers, repeat| Event::KeyDown {
            timestamp: 0,
            window_id,
            keycode: Some(code),
            scancode: None,
            keymod: modifiers,
            repeat,
        };
        let window_event = |win_event| Event::Window {
            timestamp: 0,
            window_id,
            win_event,
        };
        let mut dispatch = |event, demo: &mut Demo, surface: &mut Headless| -> io::Result<bool> {
            // Drain native window events before enqueueing the controlled test input.
            events.poll_iter().for_each(drop);
            event_queue.push_event(event).map_err(host_error)?;
            let mut running = true;
            for queued in events.poll_iter() {
                running &= handle(queued, demo, surface, |action| actions.push(action));
            }
            Ok(running)
        };

        assert!(redraw(
            &mut demo,
            &mut surface,
            &mut canvas,
            &mut texture,
            started
        )?);
        canvas.copy(&texture, None, None).map_err(host_error)?;
        let initial_pixels = canvas
            .read_pixels(None, PixelFormatEnum::RGBA32)
            .map_err(host_error)?;
        assert!(demo.semantic_tree().buttons[0].focused);
        assert!(dispatch(
            key(Keycode::Tab, Mod::LSHIFTMOD, false),
            &mut demo,
            &mut surface
        )?);
        assert!(demo.semantic_tree().buttons[1].focused);
        assert!(dispatch(
            key(Keycode::Return, Mod::NOMOD, false),
            &mut demo,
            &mut surface
        )?);
        assert!(dispatch(
            key(Keycode::Space, Mod::NOMOD, true),
            &mut demo,
            &mut surface
        )?);
        assert!(dispatch(
            window_event(WindowEvent::Minimized),
            &mut demo,
            &mut surface
        )?);
        assert!(!redraw(
            &mut demo,
            &mut surface,
            &mut canvas,
            &mut texture,
            started
        )?);
        assert!(dispatch(
            window_event(WindowEvent::Restored),
            &mut demo,
            &mut surface
        )?);
        assert!(redraw(
            &mut demo,
            &mut surface,
            &mut canvas,
            &mut texture,
            started
        )?);
        assert!(!redraw(
            &mut demo,
            &mut surface,
            &mut canvas,
            &mut texture,
            started
        )?);
        canvas.copy(&texture, None, None).map_err(host_error)?;
        let focused_pixels = canvas
            .read_pixels(None, PixelFormatEnum::RGBA32)
            .map_err(host_error)?;
        assert_ne!(focused_pixels, initial_pixels);
        let mouse_down = Event::MouseButtonDown {
            timestamp: 0,
            window_id,
            which: 0,
            mouse_btn: MouseButton::Left,
            clicks: 1,
            x: 20,
            y: 50,
        };
        let mouse_up = Event::MouseButtonUp {
            timestamp: 0,
            window_id,
            which: 0,
            mouse_btn: MouseButton::Left,
            clicks: 1,
            x: 20,
            y: 50,
        };
        assert!(dispatch(mouse_down.clone(), &mut demo, &mut surface)?);
        assert!(demo.semantic_tree().buttons[0].focused);
        assert!(dispatch(
            window_event(WindowEvent::FocusLost),
            &mut demo,
            &mut surface
        )?);
        assert!(dispatch(mouse_up.clone(), &mut demo, &mut surface)?);
        assert!(dispatch(mouse_down, &mut demo, &mut surface)?);
        assert!(dispatch(mouse_up, &mut demo, &mut surface)?);

        assert!(!dispatch(
            window_event(WindowEvent::Close),
            &mut demo,
            &mut surface
        )?);
        assert_eq!(actions, [Action::Cancel, Action::Accept]);
        let mut driver = SdlDriver {
            video: &video,
            canvas: None,
            surface: Headless::new(lifecycle::SIZE).map_err(gui_error)?,
            displayed: None,
        };
        driver.canvas = Some(driver.create_canvas());
        lifecycle::run(&mut driver);
        Ok(())
    }
}
