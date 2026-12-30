// SPDX-License-Identifier: MIT OR Apache-2.0

//! Two programs that browsers and Electron's programs from Flathub are started through: `zypak-wrapper` and `cobalt`.
//!
//! They are there because of Flatpak, which does not let an app use namespaces. Chromium cannot confine its processes for
//! web pages then, so these two have it ask Flatpak for that instead, over D-Bus. On Toren Chromium's own way works, with
//! a lock that takes more away (ADR-0063). So the library starts the browser itself in place of them, and it confines its
//! processes as it does outside Flatpak. A browser whose own way fails ends.
//!
//! Chromium starts one more program for its own processes: [`has_no_filters`].

use alloc::vec::Vec;

/// It takes a program and its arguments.
const ZYPAK: [&[u8]; 2] = [b"/app/bin/zypak-wrapper.sh", b"/app/bin/zypak-wrapper"];
/// It takes arguments for the browser, which its [settings](SETTINGS) name.
const COBALT: &[u8] = b"/app/bin/cobalt";
pub(crate) const SETTINGS: &[u8] = b"/app/etc/cobalt.ini";
/// More than any has.
pub(crate) const MAX_SETTINGS: usize = 16 << 10;

/// What to start in place of one of the two.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Starter {
    /// This, with its arguments.
    Program(Vec<Vec<u8>>),
    /// What [`browsers`] finds in the settings, with the arguments that the starter has.
    Browser,
}

pub(crate) fn starter(path: &[u8], args: &[Vec<u8>]) -> Option<Starter> {
    if path == COBALT {
        return Some(Starter::Browser);
    }
    // One without a path would have to be looked for in `PATH`.
    let program = args.get(1..).filter(|program| {
        let first = program.first();
        first.is_some_and(|first| first.contains(&b'/'))
    });
    let program = program.filter(|_| ZYPAK.contains(&path))?;
    Some(Starter::Program(program.to_vec()))
}

/// Chromium's second zygote, from which it copies the processes that may still open files, such as the one for graphics.
/// These have no lock but a filter, with a helper beside them that opens files for them and has a filter that allows that.
/// Toren refuses such a filter, because it could not make it true (`seccomp.rs`), and Chromium would end. So these processes
/// hear when they ask whether there are filters that there are none, and go on with the rights of the browser. The processes
/// for web pages are copies of the first zygote, which has the real lock, and are not touched by this.
pub(crate) fn has_no_filters(args: &[Vec<u8>]) -> bool {
    let has = |wanted: &[u8]| args.iter().skip(1).any(|arg| arg == wanted);
    has(b"--type=zygote") && has(b"--no-zygote-sandbox")
}

/// Where the browser may be, by the text of the settings. The first that is there counts.
pub(crate) fn browsers(settings: &[u8]) -> Vec<Vec<u8>> {
    let mut in_group = false;
    let (mut name, mut place) = (None, None);
    for line in settings.split(|byte| *byte == b'\n') {
        let line = line.trim_ascii();
        if line.starts_with(b"[") {
            in_group = line == b"[Application]";
        }
        let Some(at) = line.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        let (key, value) = line.split_at(at);
        let value = value.get(1..).unwrap_or_default().trim_ascii();
        match key.trim_ascii() {
            _ if !in_group || value.is_empty() => {}
            b"EntryPoint" => place = Some(value.to_vec()),
            b"Name" => name = Some(value),
            _ => {}
        }
    }
    let usual = |name: &[u8]| {
        [
            [b"/app/", name, b"/", name].concat(),
            [b"/app/extra/", name].concat(),
        ]
    };
    match place {
        Some(place) => alloc::vec![place],
        None => name.into_iter().flat_map(usual).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::ToOwned;

    fn words(text: &str) -> Vec<Vec<u8>> {
        let words = text.split_whitespace();
        words.map(|word| word.to_owned().into_bytes()).collect()
    }

    #[test]
    fn what_is_started_instead() {
        let program = |path: &str, args: &str| starter(path.as_bytes(), &words(args));
        for path in ["/app/bin/zypak-wrapper", "/app/bin/zypak-wrapper.sh"] {
            let expected = Some(Starter::Program(words("/app/code/code --new")));
            assert_eq!(program(path, "zypak /app/code/code --new"), expected);
            // It says itself what is wrong.
            for args in ["zypak", "", "zypak code"] {
                assert_eq!(program(path, args), None);
            }
        }
        assert_eq!(program("/app/bin/cobalt", "cobalt"), Some(Starter::Browser));
        for other in ["/app/bin/code", "/usr/bin/cobalt", "/home/zypak-wrapper"] {
            assert_eq!(program(other, "a /app/code/code"), None);
        }
    }

    #[test]
    fn only_the_second_zygote_has_no_filters() {
        for (args, expected) in [
            ("chrome --type=zygote --no-zygote-sandbox --lang=sv", true),
            ("chrome --type=zygote", false),
            ("chrome --no-zygote-sandbox", false),
            ("--type=zygote --no-zygote-sandbox", false),
            ("", false),
        ] {
            assert_eq!(has_no_filters(&words(args)), expected, "{args}");
        }
    }

    #[test]
    fn the_browser_in_the_settings() {
        let cases = [
            (
                "[Application]\nEntryPoint=/app/chromium/chrome\n\n[DefaultFeatures]\nEnabled=A\n",
                "/app/chromium/chrome",
            ),
            (
                "# x\n[Application]\nName=brave\nConfigDir=B/C\n[Zypak]\nName=other\n",
                "/app/brave/brave /app/extra/brave",
            ),
            (
                "[Application]\n Name = v\r\nEntryPoint = /app/w/w\r\n",
                "/app/w/w",
            ),
            ("[Application]\nName=\n", ""),
            ("Name=a\n[Zypak]\nEntryPoint=/app/a\n", ""),
            ("", ""),
        ];
        for (settings, expected) in cases {
            assert_eq!(browsers(settings.as_bytes()), words(expected), "{settings}");
        }
    }
}
