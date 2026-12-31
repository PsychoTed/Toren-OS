// SPDX-License-Identifier: MIT OR Apache-2.0
//! The user's Downloads, of which an app from the library sees a folder of its own (docs/COMPATIBILITY.md): what a browser
//! saves is where the user looks for it, and no app sees what another one has fetched.

use core::fmt::{self, Write};

/// The folders of the computer that an app asks for in its `metadata` (`filesystems`): whether Downloads is one of them.
pub fn wants<'a>(mut asked_for: impl Iterator<Item = &'a str>) -> bool {
    asked_for.any(|folder| {
        // `:ro`, `:rw` or `:create`.
        let folder = folder.split(':').next();
        matches!(folder, Some("xdg-download" | "home" | "host"))
    })
}

/// Whether an app that asks for this can have all of the user's files, and then whether it only wants to read them. Not one that
/// asks for a few folders: it would get more than it wants.
pub fn wants_all<'a>(asked_for: impl Iterator<Item = &'a str>) -> Option<bool> {
    let all = asked_for.filter_map(|folder| match folder.split_once(':') {
        Some(("home" | "host", how)) => Some(how == "ro"),
        None if matches!(folder, "home" | "host") => Some(false),
        _ => None,
    });
    all.reduce(|before, to_read| before && to_read)
}

/// What the app's folder is called at the `attempt`, from 1 on. The name is a stranger's text, and other apps can have it too.
pub fn write_label(out: &mut impl Write, name: &str, id: &str, attempt: u32) -> fmt::Result {
    let fits = !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', ':', '\0']);
    out.write_str(if fits { name } else { id })?;
    match attempt {
        1 => Ok(()),
        _ => write!(out, " {attempt}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_that_ask_for_downloads() {
        for asked_for in [
            "xdg-download",
            "xdg-config/gtk-3.0:ro;xdg-download:rw",
            "home",
            "host:ro",
        ] {
            assert!(wants(asked_for.split(';')), "{asked_for}");
        }
        for asked_for in [
            "",
            "xdg-documents;home/.local/share:create;host-etc",
            "!home",
        ] {
            assert!(!wants(asked_for.split(';')), "{asked_for}");
        }
    }

    #[test]
    fn apps_that_ask_for_all_files() {
        for (asked_for, wants) in [
            ("home", Some(false)),
            ("xdg-run/x;host:ro", Some(true)),
            ("host:ro;home:create", Some(false)),
            ("xdg-music", None),
            ("home/.local;host-etc;!home;~/x", None),
            ("", None),
        ] {
            assert_eq!(wants_all(asked_for.split(';')), wants, "{asked_for}");
        }
    }

    #[test]
    fn labels() {
        let label = |name, attempt| {
            let mut label = String::new();
            write_label(&mut label, name, "org.example.App", attempt).unwrap();
            label
        };
        assert_eq!(label("Hello World", 1), "Hello World");
        assert_eq!(label("Hello World", 3), "Hello World 3");
        for bad in ["", "..", ".hidden", "a/b", "C:"] {
            assert_eq!(label(bad, 1), "org.example.App");
        }
    }
}
