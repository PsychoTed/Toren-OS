// SPDX-License-Identifier: MIT OR Apache-2.0
//! What `fetch` and `udp` need besides the network: an address taken apart, the little of HTTP
//! there is, and an answer made into text that can be shown. The other side is a stranger: nothing that it sends reaches the console as
//! anything but text.

/// Where a page is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Page<'a> {
    /// The host, with the port if one was given.
    pub place: &'a str,
    pub host: &'a str,
    pub port: u16,
    /// Begins with `/`, or is empty.
    pub path: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bad {
    Address,
    /// `https`: there is no TLS yet.
    Secure,
}

/// `[http://]host[:port][/path]`
pub fn page(text: &str) -> Result<Page<'_>, Bad> {
    let rest = match text.split_once("://") {
        Some(("http", rest)) => rest,
        Some(("https", _)) => return Err(Bad::Secure),
        Some(_) => return Err(Bad::Address),
        None => text,
    };
    // What follows `#` is for whoever shows the page.
    let rest = rest.split('#').next().unwrap_or("");
    let (place, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (host, port) = match place.split_once(':') {
        Some((host, port)) => (host, port.parse().map_err(|_| Bad::Address)?),
        None => (place, 80),
    };
    // A space or a line end would end the request's first line, and the rest be a header.
    let whole = path.bytes().all(|b| b.is_ascii_graphic());
    if !is_host(host) || port == 0 || !whole {
        return Err(Bad::Address);
    }
    Ok(Page {
        place,
        host,
        port,
        path,
    })
}

fn is_host(text: &str) -> bool {
    let valid = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
    !text.is_empty() && text.bytes().all(valid)
}

/// A text for a machine and port.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Datagram<'a> {
    pub host: &'a str,
    pub port: u16,
    pub text: &'a str,
}

/// `host:port text`
pub fn datagram(args: &str) -> Option<Datagram<'_>> {
    let (place, text) = args.trim().split_once(' ')?;
    let (host, port) = place.split_once(':')?;
    let port = port.parse().ok().filter(|&port| port != 0)?;
    is_host(host).then_some(Datagram { host, port, text })
}

/// One line of the answer's head: more than this is cut.
const LINE: usize = 200;

/// Takes the answer apart as it comes.
pub struct Answer {
    line: [u8; LINE],
    length: usize,
    first: bool,
    body: bool,
    text: Text,
}

impl Answer {
    pub const fn new() -> Self {
        Self {
            line: [0; LINE],
            length: 0,
            first: true,
            body: false,
            text: Text::new(),
        }
    }

    /// `show` gets the first line, where the page has moved to, and the page itself.
    pub fn take(&mut self, bytes: &[u8], show: &mut impl FnMut(char)) {
        for &byte in bytes {
            if self.body {
                self.text.take(byte, show);
            } else if byte != b'\n' {
                if let Some(to) = self.line.get_mut(self.length) {
                    *to = byte;
                    self.length += 1;
                }
            } else {
                self.head(show);
            }
        }
    }

    fn head(&mut self, show: &mut impl FnMut(char)) {
        let line = self.line[..self.length].trim_ascii_end();
        let wanted = line
            .get(..9)
            .is_some_and(|name| name.eq_ignore_ascii_case(b"location:"));
        if self.first || wanted {
            let mut text = Text::new();
            line.iter().for_each(|&byte| text.take(byte, show));
            show('\n');
        }
        self.body = line.is_empty();
        self.first = false;
        self.length = 0;
    }
}

/// UTF-8 made into characters that can be shown.
pub struct Text {
    bytes: [u8; 4],
    length: usize,
}

impl Text {
    pub const fn new() -> Self {
        Self {
            bytes: [0; 4],
            length: 0,
        }
    }

    pub fn take(&mut self, byte: u8, show: &mut impl FnMut(char)) {
        self.bytes[self.length] = byte;
        self.length += 1;
        match core::str::from_utf8(&self.bytes[..self.length]) {
            Ok(text) => {
                // One character. Control characters could change the console's colours or clear it.
                for c in text.chars() {
                    match c {
                        '\n' => show('\n'),
                        '\t' => show(' '),
                        c if c.is_control() => {}
                        c => show(c),
                    }
                }
                self.length = 0;
            }
            // The rest of it comes later.
            Err(error) if error.error_len().is_none() => {}
            Err(_) => {
                show('?');
                let alone = self.length == 1;
                self.length = 0;
                // The byte that did not belong may begin the next character.
                if !alone {
                    self.take(byte, show);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_text_for_a_machine_and_port() {
        let good = Datagram {
            host: "a.test",
            port: 7,
            text: "one  two",
        };
        assert_eq!(datagram(" a.test:7 one  two "), Some(good));
        for bad in [
            "",
            "a.test",
            "a.test:7",
            "a.test:0 x",
            "a.test:65536 x",
            ":7 x",
            "a/b:7 x",
            "a.test x",
        ] {
            assert_eq!(datagram(bad), None, "{bad}");
        }
    }

    #[test]
    fn addresses() {
        let page_at = |place: &'static str, port, path| {
            let host = place.split(':').next().unwrap();
            Ok(Page {
                place,
                host,
                port,
                path,
            })
        };
        assert_eq!(page("example.com"), page_at("example.com", 80, ""));
        assert_eq!(
            page("http://example.com/a?b=c#d"),
            page_at("example.com", 80, "/a?b=c")
        );
        assert_eq!(
            page("10.0.2.100:8080/x"),
            page_at("10.0.2.100:8080", 8080, "/x")
        );
        assert_eq!(page("https://example.com"), Err(Bad::Secure));
        for bad in [
            "",
            "/x",
            "http://",
            "ftp://example.com",
            "user@example.com",
            "example.com:0",
            "example.com:99999",
            "example.com:",
            "a b/",
            "a/b c",
            "a/\r\nHost: b",
        ] {
            assert_eq!(page(bad), Err(Bad::Address), "{bad:?}");
        }
    }

    fn shown(answer: &[u8], piece: usize) -> String {
        let (mut taken, mut out) = (Answer::new(), String::new());
        for part in answer.chunks(piece.max(1)) {
            taken.take(part, &mut |c| out.push(c));
        }
        out
    }

    #[test]
    fn an_answer_in_any_pieces() {
        let answer = "HTTP/1.0 200 OK\r\nServer: x\r\nLOCATION: http://y/\r\n\r\nHej å\n\tslut\n";
        for piece in 1..answer.len() {
            assert_eq!(
                shown(answer.as_bytes(), piece),
                "HTTP/1.0 200 OK\nLOCATION: http://y/\nHej å\n slut\n"
            );
        }
    }

    #[test]
    fn a_page_cannot_reach_the_console() {
        let answer =
            b"HTTP/1.0 200 \x1b[2J\n\n\x1b[31mred\x07\x08\xc2\x9b2J \xff\xc3(\xe2\x82\xe2\x82\xac";
        assert_eq!(shown(answer, 1), "HTTP/1.0 200 [2J\n[31mred2J ??(?\u{20ac}");
    }

    proptest! {
        #[test]
        fn nothing_but_text_is_shown(bytes in proptest::collection::vec(any::<u8>(), 0..600)) {
            let all = shown(&bytes, 7);
            prop_assert!(all.chars().all(|c| c == '\n' || !c.is_control()));
        }
    }
}
