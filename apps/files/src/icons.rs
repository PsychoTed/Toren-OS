// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app's own small drawings, in the theme's colours. Each is 24 units
//! square.

use toren_gui::app::{Canvas, EntryKind, Role, canvas, path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Entry(EntryKind),
    Home,
    Documents,
    Pictures,
    Downloads,
    Music,
    Videos,
    Trash,
    System,
    Apps,
    Network,
    Back,
    Forward,
    Up,
    Refresh,
    Ascending,
    Descending,
}

const LINE: f32 = 1.8;

pub fn icon<M>(icon: Icon, role: Role) -> Canvas<M> {
    let c = canvas(24.0, 24.0);
    match icon {
        Icon::Entry(EntryKind::Folder) => c
            .fill_path(
                path()
                    .move_to(2.5, 5.0)
                    .line_to(9.0, 5.0)
                    .line_to(11.5, 7.5)
                    .line_to(21.5, 7.5)
                    .line_to(21.5, 19.5)
                    .line_to(2.5, 19.5)
                    .close(),
                role,
            )
            .line(3.5, 10.0, 20.5, 10.0, 1.2, Role::Background),
        Icon::Entry(kind) => {
            let c = page(c, role);
            if kind == EntryKind::Link {
                c.line(9.0, 16.5, 14.5, 11.0, LINE, role)
                    .line(10.5, 11.0, 14.5, 11.0, LINE, role)
                    .line(14.5, 11.0, 14.5, 15.0, LINE, role)
            } else {
                c
            }
        }
        Icon::Documents => page(c, role)
            .line(8.5, 12.0, 15.5, 12.0, 1.4, role)
            .line(8.5, 15.0, 15.5, 15.0, 1.4, role)
            .line(8.5, 18.0, 13.0, 18.0, 1.4, role),
        Icon::Home => c
            .stroke_path(
                path()
                    .move_to(2.5, 12.0)
                    .line_to(12.0, 3.5)
                    .line_to(21.5, 12.0),
                LINE,
                role,
            )
            .stroke_path(
                path()
                    .move_to(5.5, 10.5)
                    .line_to(5.5, 20.0)
                    .line_to(18.5, 20.0)
                    .line_to(18.5, 10.5),
                LINE,
                role,
            ),
        Icon::Pictures => c
            .stroke_rect(3.0, 4.5, 18.0, 15.0, LINE, role)
            .circle(8.5, 9.5, 1.8, role)
            .fill_path(
                path()
                    .move_to(5.0, 17.5)
                    .line_to(10.0, 12.5)
                    .line_to(12.5, 15.0)
                    .line_to(15.5, 11.5)
                    .line_to(19.0, 17.5)
                    .close(),
                role,
            ),
        Icon::Downloads => c
            .line(12.0, 3.5, 12.0, 14.5, LINE, role)
            .stroke_path(
                path()
                    .move_to(7.0, 10.0)
                    .line_to(12.0, 15.0)
                    .line_to(17.0, 10.0),
                LINE,
                role,
            )
            .line(4.0, 20.0, 20.0, 20.0, LINE, role),
        Icon::Music => c
            .circle(7.0, 17.5, 3.0, role)
            .circle(17.0, 15.5, 3.0, role)
            .stroke_path(
                path()
                    .move_to(9.2, 17.5)
                    .line_to(9.2, 6.0)
                    .line_to(19.2, 4.0)
                    .line_to(19.2, 15.5),
                LINE,
                role,
            ),
        Icon::Videos => c.stroke_rect(3.0, 5.0, 18.0, 14.0, LINE, role).fill_path(
            path()
                .move_to(10.0, 8.5)
                .line_to(15.5, 12.0)
                .line_to(10.0, 15.5)
                .close(),
            role,
        ),
        Icon::Trash => c
            .line(4.0, 6.5, 20.0, 6.5, LINE, role)
            .stroke_path(
                path()
                    .move_to(9.0, 6.0)
                    .line_to(9.0, 3.5)
                    .line_to(15.0, 3.5)
                    .line_to(15.0, 6.0),
                LINE,
                role,
            )
            .stroke_path(
                path()
                    .move_to(6.0, 7.0)
                    .line_to(7.0, 20.5)
                    .line_to(17.0, 20.5)
                    .line_to(18.0, 7.0),
                LINE,
                role,
            )
            .line(10.2, 10.5, 10.2, 17.0, 1.4, role)
            .line(13.8, 10.5, 13.8, 17.0, 1.4, role),
        // Four tiles, one of them open.
        Icon::Apps => c
            .fill_rect(3.5, 3.5, 7.0, 7.0, role)
            .fill_rect(13.5, 3.5, 7.0, 7.0, role)
            .fill_rect(3.5, 13.5, 7.0, 7.0, role)
            .stroke_rect(14.3, 14.3, 5.4, 5.4, 1.6, role),
        // A disk with its light.
        Icon::System => c
            .stroke_rect(3.0, 4.0, 18.0, 7.0, LINE, role)
            .stroke_rect(3.0, 13.0, 18.0, 7.0, LINE, role)
            .circle(17.0, 7.5, 1.3, role)
            .circle(17.0, 16.5, 1.3, role)
            .line(6.5, 7.5, 12.0, 7.5, 1.4, role)
            .line(6.5, 16.5, 12.0, 16.5, 1.4, role),
        Icon::Network => c
            .stroke_circle(12.0, 12.0, 9.0, LINE, role)
            .line(3.0, 12.0, 21.0, 12.0, 1.4, role)
            .stroke_path(
                path()
                    .move_to(12.0, 3.0)
                    .quad_to(4.0, 12.0, 12.0, 21.0)
                    .quad_to(20.0, 12.0, 12.0, 3.0),
                1.4,
                role,
            ),
        Icon::Back => arrow(c, role, |x, y| (x, y)),
        Icon::Forward => arrow(c, role, |x, y| (24.0 - x, y)),
        Icon::Up => arrow(c, role, |x, y| (y, x)),
        Icon::Ascending => c.fill_path(
            path()
                .move_to(4.0, 16.0)
                .line_to(12.0, 7.0)
                .line_to(20.0, 16.0)
                .close(),
            role,
        ),
        Icon::Descending => c.fill_path(
            path()
                .move_to(4.0, 8.0)
                .line_to(12.0, 17.0)
                .line_to(20.0, 8.0)
                .close(),
            role,
        ),
        Icon::Refresh => c
            .stroke_path(
                path()
                    .move_to(18.5, 9.0)
                    .cubic_to(15.0, 3.0, 5.0, 5.0, 5.0, 12.0)
                    .cubic_to(5.0, 19.5, 15.5, 21.0, 18.5, 15.0),
                LINE,
                role,
            )
            .stroke_path(
                path()
                    .move_to(19.0, 4.0)
                    .line_to(19.0, 9.5)
                    .line_to(13.5, 9.5),
                LINE,
                role,
            ),
    }
}

/// A sheet with a folded corner.
fn page<M>(c: Canvas<M>, role: Role) -> Canvas<M> {
    c.stroke_path(
        path()
            .move_to(5.5, 3.0)
            .line_to(14.5, 3.0)
            .line_to(18.5, 7.0)
            .line_to(18.5, 21.0)
            .line_to(5.5, 21.0)
            .close(),
        LINE,
        role,
    )
    .stroke_path(
        path()
            .move_to(14.0, 3.5)
            .line_to(14.0, 7.5)
            .line_to(18.0, 7.5),
        1.2,
        role,
    )
}

/// An arrow to the left, turned by `at`.
fn arrow<M>(c: Canvas<M>, role: Role, at: impl Fn(f32, f32) -> (f32, f32)) -> Canvas<M> {
    let [tip, tail, top, bottom] =
        [(5.0, 12.0), (19.0, 12.0), (11.0, 6.0), (11.0, 18.0)].map(|(x, y)| at(x, y));
    c.line(tip.0, tip.1, tail.0, tail.1, 2.0, role).stroke_path(
        path()
            .move_to(top.0, top.1)
            .line_to(tip.0, tip.1)
            .line_to(bottom.0, bottom.1),
        2.0,
        role,
    )
}
