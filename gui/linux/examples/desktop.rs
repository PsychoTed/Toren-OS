// SPDX-License-Identifier: MIT OR Apache-2.0

use sdl2::{
    event::{Event, WindowEvent},
    keyboard::{Keycode, Mod},
    mouse::MouseButton,
    pixels::PixelFormatEnum,
};
use toren_gui::{
    Action, Demo, FrameId, Key, Locale, Size, Theme,
    compositor::{Desktop, Point, SurfaceId},
    headless::Headless,
};

const WIDTH: u32 = 360;
const HEIGHT: u32 = 220;
const TITLE_HEIGHT: usize = 18;
const APP: Size = Size {
    width: 192,
    height: 80,
};
const SCREEN: Size = Size {
    width: WIDTH as usize,
    height: HEIGHT as usize,
};
const BACKGROUND: [u8; 3] = [16, 20, 28];

const POSITIONS: [Point; 2] = [Point { x: 32, y: 38 }, Point { x: 116, y: 83 }];
const APP_COLORS: [[u8; 3]; 2] = [[36, 44, 66], [59, 39, 55]];

struct App {
    demo: Demo,
    surface: Headless,
    pixels: Vec<[u8; 4]>,
}

impl App {
    fn new(background: [u8; 3]) -> Result<Self, String> {
        Ok(Self {
            demo: Demo::new(
                Locale::English,
                Theme {
                    background,
                    ..Theme::default()
                },
            ),
            surface: Headless::new(APP).map_err(gui_error)?,
            pixels: vec![[0; 4]; APP.width * APP.height],
        })
    }

    fn render(&mut self) -> Result<Option<FrameId>, String> {
        if let Some(frame) = self.demo.draw(&mut self.surface).map_err(gui_error)? {
            self.surface.signal_acquire(frame).map_err(gui_error)?;
            self.pixels
                .copy_from_slice(self.surface.pixels(frame).map_err(gui_error)?);
            return Ok(Some(frame));
        }
        Ok(None)
    }
}

fn main() -> Result<(), String> {
    let sdl = sdl2::init()?;
    let video = sdl.video()?;
    let mut canvas = video
        .window("Toren desktop prototype", WIDTH, HEIGHT)
        .position_centered()
        .build()
        .map_err(|error| error.to_string())?
        .into_canvas()
        .software()
        .build()
        .map_err(|error| error.to_string())?;
    let creator = canvas.texture_creator();
    let mut texture = creator
        .create_texture_streaming(PixelFormatEnum::RGBA32, WIDTH, HEIGHT)
        .map_err(|error| error.to_string())?;
    let mut desktop = Desktop::new(SCREEN, APP, POSITIONS)
        .and_then(|desktop| desktop.with_title_bar(TITLE_HEIGHT))
        .map_err(gui_error)?;
    let mut apps = [
        Some(App::new(APP_COLORS[0])?),
        Some(App::new(APP_COLORS[1])?),
    ];
    let mut output = vec![[0; 4]; SCREEN.width * SCREEN.height];
    let mut events = sdl.event_pump()?;
    loop {
        let [first, second] = &mut apps;
        let frames = [
            first.as_mut().map(App::render).transpose()?.flatten(),
            second.as_mut().map(App::render).transpose()?.flatten(),
        ];
        let pixels = apps
            .each_ref()
            .map(|app| app.as_ref().map_or(&[][..], |app| app.pixels.as_slice()));
        desktop
            .compose(&mut output, pixels, BACKGROUND)
            .map_err(gui_error)?;
        texture
            .update(None, output.as_flattened(), SCREEN.width * 4)
            .map_err(|error| error.to_string())?;
        canvas.copy(&texture, None, None)?;
        canvas.present();
        for (app, frame) in apps.iter_mut().zip(frames) {
            if let (Some(app), Some(frame)) = (app, frame) {
                app.surface.present(frame, 0).map_err(gui_error)?;
                app.surface.release(frame).map_err(gui_error)?;
            }
        }

        match events.wait_event() {
            Event::Quit { .. }
            | Event::Window {
                win_event: WindowEvent::Close,
                ..
            } => break,
            Event::Window {
                win_event: WindowEvent::FocusLost | WindowEvent::Hidden | WindowEvent::Minimized,
                ..
            } => {
                desktop.cancel_pointer();
                for app in apps.iter_mut().flatten() {
                    app.demo.cancel_pointer();
                }
            }
            Event::MouseMotion { x, y, .. } => desktop.drag_to(Point { x, y }),
            Event::MouseButtonDown {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } => {
                for app in apps.iter_mut().flatten() {
                    app.demo.cancel_pointer();
                }
                if let Some(hit) = desktop.pointer_down(Point { x, y })
                    && let Some(app) = &mut apps[hit.surface.index()]
                {
                    app.demo.pointer_down(hit.x, hit.y);
                }
                if let Some(id) = desktop.focused() {
                    println!("Focused app {}", id.index() + 1);
                }
            }
            Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } => {
                if let Some(hit) = desktop.pointer_up(Point { x, y })
                    && let Some(app) = &mut apps[hit.surface.index()]
                    && let Some(action) = app.demo.pointer_up(hit.x, hit.y)
                {
                    println!("App {}: {action:?}", hit.surface.index() + 1);
                }
                for app in apps.iter_mut().flatten() {
                    app.demo.cancel_pointer();
                }
            }
            Event::KeyDown {
                keycode: Some(code),
                keymod,
                repeat: false,
                ..
            } => {
                if let Some(id) = match code {
                    Keycode::F2 => Some(SurfaceId::First),
                    Keycode::F3 => Some(SurfaceId::Second),
                    _ => None,
                } {
                    toggle_app(&mut desktop, &mut apps, id)?;
                    let action = if desktop.is_attached(id) {
                        "Opened"
                    } else {
                        "Closed"
                    };
                    println!("{action} app {}", id.index() + 1);
                } else if let Some((id, action)) = key(&mut desktop, &mut apps, code, keymod) {
                    println!("App {}: {action:?}", id.index() + 1);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn toggle_app(
    desktop: &mut Desktop,
    apps: &mut [Option<App>; 2],
    id: SurfaceId,
) -> Result<(), String> {
    let index = id.index();
    if desktop.is_attached(id) {
        desktop.detach(id);
        apps[index] = None;
    } else {
        apps[index] = Some(App::new(APP_COLORS[index])?);
        for app in apps.iter_mut().flatten() {
            app.demo.cancel_pointer();
        }
        desktop.attach(id, POSITIONS[index]);
    }
    Ok(())
}

fn key(
    desktop: &mut Desktop,
    apps: &mut [Option<App>; 2],
    code: Keycode,
    modifiers: Mod,
) -> Option<(SurfaceId, Action)> {
    let focused = desktop.focused()?;
    let (dx, dy) = match code {
        Keycode::Left => (-12, 0),
        Keycode::Right => (12, 0),
        Keycode::Up => (0, -12),
        Keycode::Down => (0, 12),
        _ => {
            let input = match code {
                Keycode::Tab if modifiers.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD) => {
                    Key::ShiftTab
                }
                Keycode::Tab => Key::Tab,
                Keycode::Return | Keycode::KpEnter => Key::Enter,
                Keycode::Space => Key::Space,
                _ => return None,
            };
            return apps[focused.index()]
                .as_mut()?
                .demo
                .key(input)
                .map(|action| (focused, action));
        }
    };
    let position = desktop.position(focused);
    desktop.move_visible(
        focused,
        Point {
            x: position.x.saturating_add(dx),
            y: position.y.saturating_add(dy),
        },
    );
    None
}

fn gui_error(error: toren_gui::Error) -> String {
    format!("{error:?}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_actions_and_movement_follow_the_clicked_surface() {
        let mut desktop = Desktop::new(
            SCREEN,
            APP,
            [Point { x: 32, y: 38 }, Point { x: 116, y: 83 }],
        )
        .unwrap();
        let mut apps = [
            Some(App::new(APP_COLORS[0]).unwrap()),
            Some(App::new(APP_COLORS[1]).unwrap()),
        ];

        desktop.pointer_down(Point { x: 120, y: 90 }).unwrap();
        assert_eq!(key(&mut desktop, &mut apps, Keycode::Tab, Mod::NOMOD), None);
        assert_eq!(
            key(&mut desktop, &mut apps, Keycode::Return, Mod::NOMOD),
            Some((SurfaceId::Second, Action::Cancel))
        );
        desktop.pointer_down(Point { x: 40, y: 50 }).unwrap();
        assert_eq!(
            key(&mut desktop, &mut apps, Keycode::Return, Mod::NOMOD),
            Some((SurfaceId::First, Action::Accept))
        );
        assert_eq!(
            key(&mut desktop, &mut apps, Keycode::Left, Mod::NOMOD),
            None
        );
        assert_eq!(desktop.position(SurfaceId::First).x, 20);
        assert_eq!(desktop.position(SurfaceId::Second).x, 116);
        assert_eq!(desktop.pointer_down(Point { x: 0, y: 0 }), None);
        assert_eq!(
            key(&mut desktop, &mut apps, Keycode::Return, Mod::NOMOD),
            None
        );
    }
}
