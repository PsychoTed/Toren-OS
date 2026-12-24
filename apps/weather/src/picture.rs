// SPDX-License-Identifier: MIT OR Apache-2.0
//! A drawing for each kind of weather, in the colours of the user's theme.

use toren_gui::app::{Canvas, Paint, Role, Text, canvas, path};
use toren_weather::Sky;

/// A square drawing. `name` is what a screen reader says.
pub fn picture<M>(sky: Sky, is_day: bool, name: Text) -> Canvas<M> {
    let sheet = canvas(48.0, 48.0).name(name);
    match sky {
        Sky::Clear if is_day => sun(sheet, 24.0, 24.0, 10.0),
        Sky::Clear => moon(sheet, 0.0, 0.0),
        Sky::PartlyCloudy if is_day => cloud(sun(sheet, 17.0, 16.0, 7.0), 6.0),
        Sky::PartlyCloudy => cloud(moon(sheet, -7.0, -8.0), 6.0),
        Sky::Cloudy | Sky::Unknown => cloud(sheet, 0.0),
        Sky::Fog => [16.0, 24.0, 32.0].into_iter().fold(sheet, |sheet, y| {
            sheet.line(8.0, y, 40.0, y, 3.0, Role::TextDim)
        }),
        Sky::Drizzle => drops(cloud(sheet, -5.0), 4.0),
        Sky::Rain | Sky::Showers => drops(cloud(sheet, -5.0), 9.0),
        Sky::FreezingRain | Sky::Sleet => flakes(drops(cloud(sheet, -5.0), 9.0), &[24.0]),
        Sky::Snow | Sky::SnowShowers => flakes(cloud(sheet, -5.0), &[14.0, 24.0, 34.0]),
        Sky::Thunder => {
            let bolt = path()
                .move_to(27.0, 28.0)
                .line_to(19.0, 38.0)
                .line_to(24.0, 38.0)
                .line_to(21.0, 46.0)
                .line_to(31.0, 35.0)
                .line_to(26.0, 35.0)
                .close();
            cloud(sheet, -5.0).fill_path(bolt, Role::Warning)
        }
    }
}

fn sun<M>(mut sheet: Canvas<M>, x: f32, y: f32, radius: f32) -> Canvas<M> {
    // Eight rays: the points of a circle at 45 degrees from each other.
    const DIAGONAL: f32 = core::f32::consts::FRAC_1_SQRT_2;
    for (dx, dy) in [
        (1.0, 0.0),
        (DIAGONAL, DIAGONAL),
        (0.0, 1.0),
        (-DIAGONAL, DIAGONAL),
        (-1.0, 0.0),
        (-DIAGONAL, -DIAGONAL),
        (0.0, -1.0),
        (DIAGONAL, -DIAGONAL),
    ] {
        let (near, far) = (radius * 1.35, radius * 1.8);
        let (from, to) = ((x + dx * near, y + dy * near), (x + dx * far, y + dy * far));
        sheet = sheet.line(from.0, from.1, to.0, to.1, 2.0, Role::Warning);
    }
    sheet.circle(x, y, radius, Role::Warning)
}

fn moon<M>(sheet: Canvas<M>, x: f32, y: f32) -> Canvas<M> {
    let crescent = path()
        .move_to(x + 28.0, y + 11.0)
        .cubic_to(x + 9.0, y + 12.0, x + 9.0, y + 37.0, x + 28.0, y + 37.0)
        .cubic_to(x + 33.0, y + 37.0, x + 36.0, y + 34.0, x + 37.0, y + 31.0)
        .cubic_to(x + 24.0, y + 33.0, x + 19.0, y + 20.0, x + 28.0, y + 11.0)
        .close();
    sheet.fill_path(crescent, Role::Accent)
}

/// `down` moves it.
fn cloud<M>(sheet: Canvas<M>, down: f32) -> Canvas<M> {
    let paint = Paint::role(Role::Text);
    sheet
        .circle(16.0, 28.0 + down, 7.0, paint)
        .circle(24.0, 22.0 + down, 9.0, paint)
        .circle(33.0, 28.0 + down, 7.0, paint)
        .fill_rect(16.0, 25.0 + down, 17.0, 10.0, paint)
}

fn drops<M>(sheet: Canvas<M>, length: f32) -> Canvas<M> {
    [16.0, 24.0, 32.0].into_iter().fold(sheet, |sheet, x| {
        let bottom = 34.0 + length;
        sheet.line(x + 1.0, 34.0, x - length / 4.0, bottom, 2.0, Role::Accent)
    })
}

fn flakes<M>(sheet: Canvas<M>, places: &[f32]) -> Canvas<M> {
    places.iter().enumerate().fold(sheet, |sheet, (index, x)| {
        let y = if index % 2 == 0 { 36.0 } else { 41.0 };
        sheet.circle(*x, y, 2.5, Role::TextBright)
    })
}
