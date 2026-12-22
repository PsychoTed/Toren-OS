// SPDX-License-Identifier: MIT OR Apache-2.0
#![forbid(unsafe_code)]
use super::*;
use Role::{Accent, Background, Error, Ok, Surface, SurfaceRaised, TextBright, TextDim, Warning};
use game::MODES;

type Panel = Canvas<Action>;
fn tint(role: Role, alpha: u8) -> Paint {
    Paint::role(role).alpha(alpha)
}
fn style(size: f32, role: Role) -> TextStyle {
    TextStyle::new(size, role)
}
fn left(size: f32, role: Role) -> TextStyle {
    style(size, role).align(Align::Start)
}
fn number(id: MsgId, n: i64) -> Text {
    Text::id(id).with("n", n)
}

fn tile(mut p: Panel, s: &Scanner, i: usize, x: f32, y: f32, d: f32) -> Panel {
    let b = &s.board;
    let c = b.cells[i];
    let over = matches!(b.phase, Phase::Hit | Phase::Clear);
    let cx = x + d * 0.5;
    let cy = y + d * 0.5;
    let selected = s.cursor == i;
    let name = if over && c.charge {
        msg::CHARGE
    } else if over && c.marked {
        msg::WRONG
    } else if c.marked {
        msg::FLAG
    } else if !c.open {
        msg::COVERED
    } else if c.count == 0 {
        msg::EMPTY
    } else if c.count == 1 {
        msg::ONE_NEAR
    } else {
        msg::NEAR
    };
    let text = number(name, c.count as i64)
        .with("row", (i / b.width + 1) as i64)
        .with("col", (i % b.width + 1) as i64);
    p = p.region(
        region(i as u32, x, y, d, d, text)
            .selected(selected)
            .disabled(over || c.open)
            .on_press(Action::Play(i, false))
            .on_secondary_press(Action::Play(i, true)),
    );
    let r = d * 0.44;
    if over && c.charge {
        let tone = if c.marked || b.phase == Phase::Clear {
            Ok
        } else {
            Error
        };
        p = p
            .rounded_rect(
                cx - r,
                cy - r,
                2. * r,
                2. * r,
                r * 0.24,
                tint(tone, if c.open { 120 } else { 36 }),
            )
            .stroke_circle(cx, cy, r * 0.53, 2., tone)
            .circle(cx, cy, r * 0.24, tone);
        for (a, b) in [(1., 0.), (-1., 0.), (0., 1.), (0., -1.)] {
            p = p.line(
                cx + a * r * 0.5,
                cy + b * r * 0.5,
                cx + a * r * 0.78,
                cy + b * r * 0.78,
                2.,
                tone,
            )
        }
    } else if c.open {
        if c.count == 0 {
            p = p.circle(cx, cy, 1.3, tint(TextDim, 110))
        } else {
            let color = match c.count {
                1 => Accent,
                2 => Ok,
                3 => Warning,
                4 => TextBright,
                _ => Error,
            };
            p = p.text(
                x,
                y,
                d,
                d,
                Text::data(c.count.to_string()),
                style(d * 0.57, color),
            )
        }
    } else {
        // Bevel two opposite corners so the field reads as interlocking sensors.
        let cut = r * 0.31;
        let plate = path()
            .move_to(cx - r + cut, cy - r)
            .line_to(cx + r, cy - r)
            .line_to(cx + r, cy + r - cut)
            .line_to(cx + r - cut, cy + r)
            .line_to(cx - r, cy + r)
            .line_to(cx - r, cy - r + cut)
            .close();
        p = p.fill_path(plate, SurfaceRaised).line(
            cx - r + cut,
            cy - r + 0.6,
            cx + r,
            cy - r + 0.6,
            1.,
            tint(Accent, 85),
        );
        if c.marked {
            let tone = if over { Error } else { Warning };
            p = p
                .fill_path(
                    path()
                        .move_to(cx, cy - r * 0.68)
                        .line_to(cx + r * 0.54, cy)
                        .line_to(cx, cy + r * 0.68)
                        .line_to(cx - r * 0.54, cy)
                        .close(),
                    tone,
                )
                .circle(cx, cy, r * 0.21, Surface);
        } else {
            p = p.circle(cx, cy, d * 0.048, tint(Accent, 140));
        }
    }
    if selected {
        p = p.fill_rect(x, y, d, d, tint(Accent, 38));
        for (a, b) in [(1., 1.), (1., -1.), (-1., 1.), (-1., -1.)] {
            let u = cx + a * r;
            let v = cy + b * r;
            p = p.line(u, v, u - a * r * 0.56, v, 2.4, Accent).line(
                u,
                v,
                u,
                v - b * r * 0.56,
                2.4,
                Accent,
            )
        }
    }
    p
}

pub(super) fn draw(s: &Scanner) -> Element<'_, Action> {
    let b = &s.board;
    let wide = b.width > b.height;
    let d = if wide { 28. } else { 504. / b.height as f32 };
    let w = d * b.width as f32;
    let side = w + 66.;
    let width = if wide { 900. } else { side + 346. };
    let (status, tone) = match b.phase {
        Phase::Ready => (msg::READY, Accent),
        Phase::Running => (msg::RUNNING, Accent),
        Phase::Hit => (msg::HIT, Error),
        Phase::Clear => (msg::CLEAR, Ok),
    };
    let marks = b.cells.iter().filter(|c| c.marked).count();
    let remaining = b.charges.saturating_sub(marks) as i64;
    let percent = (100 * b.cells.iter().filter(|c| c.open && !c.charge).count()
        / (b.cells.len() - b.charges)) as i64;
    let mut p = canvas(width, 620.)
        .fit(Fit::Contain)
        .background(Background)
        .name(Text::id(msg::BOARD))
        .on_focus(Action::Focus);
    // Echo rings and a live sector readout.
    for r in [6., 12., 18.] {
        p = p.stroke_circle(42., 30., r, 1.6, tint(Accent, 255 - (r * 8.) as u8))
    }
    p = p
        .circle(42., 30., 3., Accent)
        .circle(52., 23., 3., TextBright)
        .text(74., 8., 245., 44., s.title(), left(26., TextBright));
    if !wide {
        p = p.text(
            295.,
            11.,
            w - 270.,
            38.,
            Text::id(msg::PRESET)
                .with("size", b.width as i64)
                .with("height", b.height as i64),
            style(16., Role::Text).align(Align::End),
        );
    }
    p = p.stroke_rect(
        24.,
        60.,
        w + 12.,
        d * b.height as f32 + 12.,
        1.,
        tint(Accent, 100),
    );
    for i in 0..b.cells.len() {
        p = tile(
            p,
            s,
            i,
            30. + (i % b.width) as f32 * d,
            66. + (i / b.width) as f32 * d,
            d,
        );
    }
    if wide {
        // Leave the full width for the 30-column field.
        p = p
            .rounded_rect(220., 10., 230., 40., 9., tint(tone, 36))
            .text(220., 10., 230., 40., Text::id(status), style(17., tone))
            .region(region(500, 220., 10., 230., 40., Text::id(status)).role(SemanticRole::Status))
            .text(
                460.,
                10.,
                145.,
                40.,
                Text::id(msg::CHARGES),
                style(16., Role::Text).align(Align::End),
            )
            .text(
                605.,
                10.,
                70.,
                40.,
                Text::data(remaining.to_string()),
                style(22., Warning),
            )
            .region(
                region(501, 460., 10., 215., 40., number(msg::REMAINING, remaining))
                    .role(SemanticRole::Label),
            )
            .text(
                675.,
                10.,
                90.,
                40.,
                Text::id(msg::TIME),
                style(16., Role::Text),
            )
            .text(
                765.,
                10.,
                120.,
                40.,
                Text::data(alloc::format!(
                    "{:02}:{:02}",
                    s.seconds / 60,
                    s.seconds % 60
                )),
                style(22., TextBright),
            )
            .region(
                region(
                    502,
                    675.,
                    10.,
                    210.,
                    40.,
                    number(msg::ELAPSED, s.seconds as i64),
                )
                .role(SemanticRole::Label),
            )
            .region(
                region(503, 24., 519., 852., 3., number(msg::SURVEY, percent))
                    .role(SemanticRole::Label),
            )
            .fill_rect(24., 519., 852. * percent as f32 / 100., 3., Accent)
            .text(
                24.,
                534.,
                290.,
                40.,
                Text::id(msg::MOUSE),
                left(14., Role::Text),
            )
            .region(
                region(521, 24., 534., 290., 40., Text::id(msg::MOUSE)).role(SemanticRole::Label),
            );
        for (j, id) in [msg::SMALL, msg::MEDIUM, msg::LARGE, msg::RESET]
            .into_iter()
            .enumerate()
        {
            let restart = id == msg::RESET;
            let active = !restart && j == s.mode;
            let x = 318. + j as f32 * 141.;
            p = p
                .rounded_rect(
                    x,
                    534.,
                    134.,
                    40.,
                    8.,
                    if restart { Accent } else { SurfaceRaised },
                )
                .text(
                    x,
                    534.,
                    134.,
                    40.,
                    Text::id(id),
                    style(
                        16.,
                        if restart {
                            Background
                        } else if active {
                            Accent
                        } else {
                            TextBright
                        },
                    ),
                )
                .region(
                    region(510 + j as u32, x, 534., 134., 40., Text::id(id))
                        .role(SemanticRole::Button)
                        .selected(active)
                        .on_press(Action::Mode(if restart { s.mode } else { j })),
                );
            if active {
                p = p.fill_rect(x + 30., 571., 74., 3., Accent)
            }
        }
    } else {
        let x = side + 20.;
        p = p
            .rounded_rect(side, 20., 324., 556., 18., Surface)
            .rounded_rect(x, 40., 284., 58., 10., tint(tone, 29))
            .circle(x + 24., 69., 10., tint(tone, 50))
            .circle(x + 24., 69., 5., tone)
            .text(x + 46., 40., 235., 58., Text::id(status), left(19., tone))
            .region(region(500, x, 40., 284., 58., Text::id(status)).role(SemanticRole::Status));
        for (j, (caption, value, description, color)) in [
            (
                msg::CHARGES,
                alloc::format!("{remaining:02}"),
                number(msg::REMAINING, remaining),
                Warning,
            ),
            (
                msg::TIME,
                alloc::format!("{:02}:{:02}", s.seconds / 60, s.seconds % 60),
                number(msg::ELAPSED, s.seconds as i64),
                TextBright,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let u = x + 148. * j as f32;
            p = p
                .text(u, 116., 138., 24., Text::id(caption), left(15., Role::Text))
                .text(u, 138., 138., 58., Text::data(value), left(37., color))
                .region(
                    region(501 + j as u32, u, 116., 138., 80., description)
                        .role(SemanticRole::Label),
                );
        }
        p = p
            .text(
                x,
                210.,
                200.,
                30.,
                Text::id(msg::PROGRESS),
                left(16., TextBright),
            )
            .text(
                x + 200.,
                210.,
                84.,
                30.,
                number(msg::PERCENT, percent),
                style(16., Accent).align(Align::End),
            )
            .region(
                region(503, x, 210., 284., 52., number(msg::SURVEY, percent))
                    .role(SemanticRole::Label),
            );
        for j in 0..40 {
            p = p.fill_rect(
                x + 7.15 * j as f32,
                248.,
                5.,
                12.,
                if j * 100 < percent * 40 {
                    Accent
                } else {
                    SurfaceRaised
                },
            )
        }
        p = p.line(x, 286., x + 284., 286., 1., tint(TextDim, 70)).text(
            x,
            302.,
            284.,
            28.,
            Text::id(msg::SIZE),
            left(16., Role::Text),
        );
        for (j, id) in [msg::SMALL, msg::MEDIUM, msg::LARGE]
            .into_iter()
            .enumerate()
        {
            let u = x + j as f32 * 96.;
            let active = s.mode == j;
            let (cols, rows, _) = MODES[j];
            p = p
                .rounded_rect(
                    u,
                    340.,
                    92.,
                    74.,
                    8.,
                    if active {
                        tint(Accent, 48)
                    } else {
                        Paint::role(SurfaceRaised)
                    },
                )
                .text(
                    u,
                    346.,
                    92.,
                    30.,
                    Text::id(id),
                    style(16., if active { Accent } else { TextBright }),
                )
                .text(
                    u,
                    374.,
                    92.,
                    25.,
                    Text::id(msg::PRESET)
                        .with("size", cols as i64)
                        .with("height", rows as i64),
                    style(13., Role::Text),
                )
                .region(
                    region(510 + j as u32, u, 340., 92., 74., Text::id(id))
                        .role(SemanticRole::Button)
                        .selected(active)
                        .on_press(Action::Mode(j)),
                );
            if active {
                p = p.rounded_rect(u + 23., 410., 46., 3., 1.5, Accent)
            }
        }
        p = p
            .rounded_rect(x, 438., 284., 58., 10., Accent)
            .text(
                x,
                438.,
                284.,
                58.,
                Text::id(msg::RESET),
                style(20., Background),
            )
            .region(
                region(520, x, 438., 284., 58., Text::id(msg::RESET))
                    .role(SemanticRole::Button)
                    .on_press(Action::Mode(s.mode)),
            )
            .text(
                x,
                510.,
                284.,
                44.,
                Text::id(msg::MOUSE),
                style(14., TextBright),
            )
            .region(
                region(521, x, 510., 284., 44., Text::id(msg::MOUSE)).role(SemanticRole::Label),
            );
    }
    p = p
        .text(
            0.,
            580.,
            width,
            40.,
            Text::id(msg::HELP),
            style(15., Role::Text),
        )
        .region(region(522, 0., 580., width, 40., Text::id(msg::HELP)).role(SemanticRole::Label));
    Element::from(p).id("scanner")
}
