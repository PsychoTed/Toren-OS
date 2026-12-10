// SPDX-License-Identifier: MIT OR Apache-2.0

use std::io::{self, Write};

use toren_gui::{Demo, Locale, Message, Size, Theme, headless::Headless};

fn main() -> io::Result<()> {
    let size = Size {
        width: 192,
        height: 80,
    };
    let locale = Locale::English;
    let mut surface = Headless::new(size).map_err(gui_error)?;
    let mut demo = Demo::new(locale, Theme::default());
    let frame = demo
        .draw(&mut surface)
        .map_err(gui_error)?
        .ok_or_else(|| io::Error::other("initial frame was not submitted"))?;
    surface.signal_acquire(frame).map_err(gui_error)?;
    surface.present(frame, 0).map_err(gui_error)?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    writeln!(
        out,
        "P6\n# {}\n{} {}\n255",
        Message::WindowTitle.text(locale),
        size.width,
        size.height
    )?;
    for pixel in surface.pixels(frame).map_err(gui_error)? {
        out.write_all(&pixel[..3])?;
    }
    out.flush()?;
    surface.release(frame).map_err(gui_error)?;
    Ok(())
}

fn gui_error(error: toren_gui::Error) -> io::Error {
    io::Error::other(format!("{error:?}"))
}
