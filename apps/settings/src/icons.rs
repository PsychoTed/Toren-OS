// SPDX-License-Identifier: MIT OR Apache-2.0
//! The drawings in the sidebar, in the theme's accent colour. Each is 24 units square.

use crate::appearance::Section;
use toren_gui::app::{Canvas, Role, canvas, path};

const LINE: f32 = 1.8;
const INK: Role = Role::Accent;

pub fn icon<M>(section: Section) -> Canvas<M> {
    let c = canvas(24.0, 24.0);
    match section {
        // A brush.
        Section::Appearance => c.line(20.5, 3.5, 11.0, 13.0, LINE, INK).fill_path(
            path()
                .move_to(9.5, 12.0)
                .line_to(12.0, 14.5)
                .cubic_to(12.5, 19.0, 8.0, 21.0, 3.5, 20.0)
                .cubic_to(6.0, 18.5, 5.0, 12.5, 9.5, 12.0)
                .close(),
            INK,
        ),
        Section::Display => c
            .stroke_rect(3.0, 4.5, 18.0, 12.0, LINE, INK)
            .line(12.0, 16.5, 12.0, 20.0, LINE, INK)
            .line(8.0, 20.0, 16.0, 20.0, LINE, INK),
        Section::Time => c.stroke_circle(12.0, 12.0, 8.5, LINE, INK).stroke_path(
            path()
                .move_to(12.0, 7.0)
                .line_to(12.0, 12.0)
                .line_to(15.5, 14.0),
            LINE,
            INK,
        ),
        Section::Locale => c
            .stroke_rect(2.5, 6.0, 19.0, 12.0, LINE, INK)
            .line(6.0, 10.0, 7.5, 10.0, LINE, INK)
            .line(10.0, 10.0, 11.5, 10.0, LINE, INK)
            .line(14.0, 10.0, 15.5, 10.0, LINE, INK)
            .line(8.0, 14.0, 16.0, 14.0, LINE, INK),
        // Two computers with a cable between them.
        Section::Network => c
            .stroke_rect(2.5, 4.0, 8.0, 6.5, LINE, INK)
            .stroke_rect(13.5, 13.5, 8.0, 6.5, LINE, INK)
            .line(6.5, 10.5, 6.5, 16.75, LINE, INK)
            .line(6.5, 16.75, 13.5, 16.75, LINE, INK),
        // A shield.
        Section::Security => c.stroke_path(
            path()
                .move_to(12.0, 3.0)
                .line_to(19.5, 6.0)
                .line_to(19.5, 11.5)
                .cubic_to(19.5, 16.0, 16.5, 19.5, 12.0, 21.0)
                .cubic_to(7.5, 19.5, 4.5, 16.0, 4.5, 11.5)
                .line_to(4.5, 6.0)
                .close(),
            LINE,
            INK,
        ),
        // An arrow down to a tray.
        Section::Updates => c
            .line(12.0, 3.5, 12.0, 14.5, LINE, INK)
            .line(7.5, 10.0, 12.0, 14.5, LINE, INK)
            .line(16.5, 10.0, 12.0, 14.5, LINE, INK)
            .stroke_path(
                path()
                    .move_to(4.0, 15.0)
                    .line_to(4.0, 20.0)
                    .line_to(20.0, 20.0)
                    .line_to(20.0, 15.0),
                LINE,
                INK,
            ),
        // A chip with its legs.
        Section::Drivers => c
            .stroke_rect(6.5, 6.5, 11.0, 11.0, LINE, INK)
            .line(10.0, 3.0, 10.0, 6.5, LINE, INK)
            .line(14.0, 3.0, 14.0, 6.5, LINE, INK)
            .line(10.0, 17.5, 10.0, 21.0, LINE, INK)
            .line(14.0, 17.5, 14.0, 21.0, LINE, INK)
            .line(3.0, 10.0, 6.5, 10.0, LINE, INK)
            .line(3.0, 14.0, 6.5, 14.0, LINE, INK)
            .line(17.5, 10.0, 21.0, 10.0, LINE, INK)
            .line(17.5, 14.0, 21.0, 14.0, LINE, INK),
        // Two switches, one on and one off.
        Section::Permissions => c
            .stroke_rect(3.0, 4.5, 18.0, 6.0, LINE, INK)
            .circle(17.5, 7.5, 1.8, INK)
            .stroke_rect(3.0, 13.5, 18.0, 6.0, LINE, INK)
            .stroke_circle(6.5, 16.5, 1.2, LINE, INK),
        Section::Logs => c
            .stroke_rect(4.0, 4.0, 16.0, 16.0, LINE, INK)
            .line(8.0, 9.0, 16.0, 9.0, LINE, INK)
            .line(8.0, 12.0, 16.0, 12.0, LINE, INK)
            .line(8.0, 15.0, 13.0, 15.0, LINE, INK),
    }
}
