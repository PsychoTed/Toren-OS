// SPDX-License-Identifier: MIT OR Apache-2.0
//! A card for each bundled theme: a small window in the theme's own colours, with its name below.

use crate::appearance::Msg;
use toren_gui::app::{
    Canvas, Paint, Palette, Role, SemanticRole, Text, TextStyle, canvas, path, region,
};
use toren_settings::Theme;
use toren_settings::import::Look;

const WIDTH: f32 = 160.0;
pub const HEIGHT: u32 = 118;
/// Where the small window ends and the name begins.
const LOW: f32 = 90.0;

/// The bundled theme with these colours.
pub fn theme_of(shown: &Palette) -> Option<Theme> {
    Theme::ALL.into_iter().find(|theme| {
        let p = theme.palette();
        [
            (p.background, Role::Background),
            (p.surface, Role::Surface),
            (p.surface_raised, Role::SurfaceRaised),
            (p.text, Role::Text),
            (p.text_bright, Role::TextBright),
            (p.text_dim, Role::TextDim),
            (p.accent, Role::Accent),
            (p.ok, Role::Ok),
            (p.warning, Role::Warning),
            (p.error, Role::Error),
        ]
        .into_iter()
        .all(|(color, role)| shown.color(role) == color)
    })
}

pub fn card(name: Text, theme: Theme, shown: bool) -> Canvas<Msg> {
    let p = theme.palette();
    let rgb = Paint::rgb;
    let (edge, line, ink) = if shown {
        (Role::Accent, 2.0, Role::TextBright)
    } else {
        (Role::SurfaceRaised, 1.0, Role::Text)
    };
    let press = region(0, 0.0, 0.0, WIDTH, HEIGHT as f32, name.clone())
        .role(SemanticRole::Button)
        .selected(shown)
        .on_press(Msg::Try(Look::Bundled(theme)));
    let (wide, high) = (WIDTH - 8.0, LOW - 8.0);
    let card = canvas(WIDTH, HEIGHT as f32)
        .rounded_rect(
            4.0 - line,
            4.0 - line,
            wide + 2.0 * line,
            high + 2.0 * line,
            8.0 + line,
            edge,
        )
        // The sidebar has two of the round corners, the page the others.
        .rounded_rect(4.0, 4.0, 60.0, high, 8.0, rgb(p.surface))
        .rounded_rect(50.0, 4.0, wide - 46.0, high, 8.0, rgb(p.background))
        .fill_rect(50.0, 4.0, 14.0, high, rgb(p.background))
        .rounded_rect(12.0, 14.0, 30.0, 8.0, 2.0, rgb(p.surface_raised))
        .rounded_rect(12.0, 28.0, 26.0, 4.0, 2.0, rgb(p.text_dim))
        .rounded_rect(12.0, 38.0, 30.0, 4.0, 2.0, rgb(p.text_dim))
        .rounded_rect(62.0, 16.0, 54.0, 5.0, 2.0, rgb(p.text))
        .rounded_rect(62.0, 28.0, 38.0, 4.0, 2.0, rgb(p.text_dim))
        .rounded_rect(112.0, 66.0, 34.0, 11.0, 3.0, rgb(p.accent))
        .text(0.0, LOW + 2.0, WIDTH, 22.0, name, TextStyle::new(15.0, ink));
    let card = if shown {
        let tick = path()
            .move_to(136.0, 18.0)
            .line_to(139.5, 21.5)
            .line_to(146.0, 14.5);
        card.circle(141.0, 18.0, 9.0, Role::Accent)
            .stroke_path(tick, 2.0, Role::Background)
    } else {
        card
    };
    card.region(press)
}
