// SPDX-License-Identifier: MIT OR Apache-2.0
//! A whole answer of a web server, for programs that want its content.

use crate::Stream;
use alloc::string::String;
use alloc::vec::Vec;
use libtoren::Endpoint;
use toren_net::protocol as np;
use toren_net::web::{Page, page};
use toren_net::why;

/// The status line and the headers together.
const HEAD_MAX: usize = 16 * 1024;

#[derive(Debug, Eq, PartialEq)]
pub struct Response {
    /// 200 is the usual one when all is well.
    pub status: u16,
    /// The status line and the headers.
    head: String,
    pub body: Vec<u8>,
}

impl Response {
    /// The first header with this name.
    pub fn header(&self, name: &str) -> Option<&str> {
        header(&self.head, name)
    }
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    let headers = head.split("\r\n").skip(1);
    let mut headers = headers.filter_map(|line| line.split_once(':'));
    let named = headers.find(|(other, _)| other.eq_ignore_ascii_case(name));
    named.map(|(_, value)| value.trim())
}

/// Asks for `page` with `GET`. An answer with more than `most` bytes is refused (`ERR_TOO_LONG`). Redirections are not
/// followed. The question names the server and the page, and nothing about who asks, except for `agent`: the name of the
/// program, for a server that wants one.
pub fn get(
    service: Endpoint,
    page: &Page<'_>,
    agent: Option<&str>,
    most: usize,
) -> Result<Response, u32> {
    let mut stream = ask(service, page, agent)?;
    collect(most, || stream.receive())
}

/// Connects and asks for `page`.
fn ask(service: Endpoint, page: &Page<'_>, agent: Option<&str>) -> Result<Stream, u32> {
    let mut stream = Stream::open(service, page)?;
    let path = if page.path.is_empty() { "/" } else { page.path };
    // Version 1.0: the server hangs up after its answer, and does not send it in chunks.
    let mut question = ["GET ", path, " HTTP/1.0\r\nHost: ", page.place, "\r\n"].concat();
    if let Some(agent) = agent {
        question += &["User-Agent: ", agent, "\r\n"].concat();
    }
    question += "\r\n";
    stream.send(question.as_bytes())?;
    Ok(stream)
}

/// How many times a server may send us on.
const MOVES: usize = 3;

/// Asks for the page at `address`, goes on to where the server says that it is, if `may` allows that place, and hands its
/// bytes to `give` as they come. An encrypted page is never followed to one that is not. Otherwise as [`Server::get`].
pub fn get_moved<E>(
    service: Endpoint,
    address: &str,
    may: fn(&Page<'_>) -> bool,
    most: u64,
    give: &mut dyn FnMut(&[u8]) -> Result<(), E>,
) -> Result<Result<(), E>, u32> {
    let mut address = String::from(address);
    for _ in 0..=MOVES {
        let page = page(&address).ok_or(np::ERR_ADDRESS)?;
        let mut stream = ask(service, &page, None)?;
        let mut more = || stream.receive();
        let head = read_head(&mut more)?;
        match next(&page, &head, may)? {
            Some(moved) => address = moved,
            None => return pass_body(head, most, more, give).map(|(given, _)| given),
        }
    }
    Err(why::ANSWER)
}

/// Where to go on from `page`, if `answer` says that it is elsewhere.
fn next(from: &Page<'_>, answer: &Head, may: fn(&Page<'_>) -> bool) -> Result<Option<String>, u32> {
    let (head, status, ..) = answer;
    if !is_moved(*status) {
        return Ok(None);
    }
    let to = header(head, "location").ok_or(why::ANSWER)?;
    // Only a whole address, or `page` would take its first folder for a server.
    let place = page(to).filter(|_| to.contains("://"));
    let place = place.filter(|to| (to.is_secure || !from.is_secure) && may(to));
    place.map(|_| Some(to.into())).ok_or(why::ANSWER)
}

fn is_moved(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// Several files of one server, one after the other over the same connection.
pub struct Server<'a> {
    service: Endpoint,
    /// Its path is what the paths of all files begin with.
    page: Page<'a>,
    stream: Option<Stream>,
}

impl<'a> Server<'a> {
    pub fn new(service: Endpoint, page: Page<'a>) -> Self {
        Server {
            service,
            page,
            stream: None,
        }
    }

    /// Closes the connection. The next file gets a new one.
    pub fn hang_up(&mut self) {
        self.stream = None;
    }

    /// Asks for the file at `path` and hands its bytes to `give` as they come. Any status but 200 is an error
    /// (`why::ANSWER`, or `ERR_NOT_FOUND` for 404), and so is a file with more than `most` bytes (`ERR_TOO_LONG`), which
    /// can be seen late. The outer error is the connection's, the inner one what `give` said.
    pub fn get<E>(
        &mut self,
        path: &str,
        most: u64,
        give: &mut dyn FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<Result<(), E>, u32> {
        let page = &self.page;
        let question = [
            "GET ",
            page.path,
            path,
            " HTTP/1.1\r\nHost: ",
            page.place,
            "\r\n\r\n",
        ]
        .concat();
        let mut old = self.stream.take();
        let (mut stream, first) = loop {
            let is_old = old.is_some();
            let mut stream = match old.take() {
                Some(stream) => stream,
                None => Stream::open(self.service, page)?,
            };
            let first = stream
                .send(question.as_bytes())
                .and_then(|()| stream.receive());
            match first {
                Ok(first) if !first.is_empty() => break (stream, first),
                // The server hung up in the meantime. It may, and says nothing of it.
                _ if is_old => {}
                Ok(_) => return Err(why::CUT),
                Err(code) => return Err(code),
            }
        };
        let mut first = Some(first);
        let more = || first.take().map_or_else(|| stream.receive(), Ok);
        let (given, can_go_on) = pass_on(most, more, give)?;
        if can_go_on {
            self.stream = Some(stream);
        }
        Ok(given)
    }
}

/// Reads one answer and hands out its content. Also says whether the connection can be used again: only if the server
/// said how much it sends and stays.
fn pass_on<E>(
    most: u64,
    mut more: impl FnMut() -> Result<Vec<u8>, u32>,
    give: &mut dyn FnMut(&[u8]) -> Result<(), E>,
) -> Result<(Result<(), E>, bool), u32> {
    let head = read_head(&mut more)?;
    pass_body(head, most, more, give)
}

/// The rest of [`pass_on`], when the head has been read.
fn pass_body<E>(
    (_, status, length, mut piece): Head,
    most: u64,
    mut more: impl FnMut() -> Result<Vec<u8>, u32>,
    give: &mut dyn FnMut(&[u8]) -> Result<(), E>,
) -> Result<(Result<(), E>, bool), u32> {
    match status {
        200 => {}
        404 => return Err(np::ERR_NOT_FOUND),
        _ => return Err(why::ANSWER),
    }
    // Without it nobody could tell a whole file from one that was cut.
    let length = length.ok_or(why::ANSWER)? as u64;
    if length > most {
        return Err(np::ERR_TOO_LONG);
    }
    let mut left = length;
    loop {
        if piece.len() as u64 > left {
            // More than was asked for.
            return Err(why::ANSWER);
        }
        left -= piece.len() as u64;
        if !piece.is_empty()
            && let Err(error) = give(&piece)
        {
            return Ok((Err(error), false));
        }
        if left == 0 {
            return Ok((Ok(()), true));
        }
        piece = more()?;
        if piece.is_empty() {
            return Err(why::CUT);
        }
    }
}

/// `more` gives the next bytes, none at the end.
fn collect(most: usize, mut more: impl FnMut() -> Result<Vec<u8>, u32>) -> Result<Response, u32> {
    let (head, status, length, mut body) = read_head(&mut more)?;
    // A server that has said how much it sends does not have to say that it is done.
    while length.is_none_or(|length| body.len() < length) {
        if length.unwrap_or(body.len()) > most {
            return Err(np::ERR_TOO_LONG);
        }
        let piece = more()?;
        if piece.is_empty() {
            break;
        }
        body.extend_from_slice(&piece);
    }
    if let Some(length) = length {
        if body.len() < length {
            return Err(why::CUT);
        }
        body.truncate(length);
    }
    if body.len() > most {
        return Err(np::ERR_TOO_LONG);
    }
    Ok(Response { status, head, body })
}

/// The status line and the headers, the status, the length of the content if the server says it, and what came of the content
/// already.
type Head = (String, u16, Option<usize>, Vec<u8>);

fn read_head(more: &mut impl FnMut() -> Result<Vec<u8>, u32>) -> Result<Head, u32> {
    let mut bytes = Vec::new();
    let (end, status, length) = loop {
        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            let (status, length) = head(&bytes[..end]).ok_or(why::ANSWER)?;
            break (end, status, length);
        }
        let piece = more()?;
        if piece.is_empty() || bytes.len() > HEAD_MAX {
            return Err(why::ANSWER);
        }
        bytes.extend_from_slice(&piece);
    };
    let body = bytes.split_off(end + 4);
    bytes.truncate(end);
    let head = String::from_utf8(bytes).map_err(|_| why::ANSWER)?;
    Ok((head, status, length, body))
}

/// The status, and the length of the content if the server says it. `None` for what is not HTTP, and for a content in
/// chunks, which nobody may send to a question in version 1.0. GitHub does when it sends us on, where the content is not read.
fn head(bytes: &[u8]) -> Option<(u16, Option<usize>)> {
    let mut lines = core::str::from_utf8(bytes).ok()?.split("\r\n");
    let (version, rest) = lines.next()?.split_once(' ')?;
    let status = rest.get(..3)?;
    if !version.starts_with("HTTP/1.") || !status.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let status = status.parse().ok()?;
    let mut length = None;
    for line in lines {
        let (name, value) = line.split_once(':')?;
        if name.eq_ignore_ascii_case("content-length") {
            let value: usize = value.trim().parse().ok()?;
            if length.replace(value).is_some_and(|other| other != value) {
                return None;
            }
        } else if name.eq_ignore_ascii_case("transfer-encoding") && !is_moved(status) {
            return None;
        }
    }
    Some((status, length))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answer when it comes in pieces of `size` bytes.
    fn answer(text: &str, size: usize, most: usize) -> Result<Response, u32> {
        let mut pieces = text.as_bytes().chunks(size);
        collect(most, || Ok(pieces.next().unwrap_or_default().to_vec()))
    }

    #[test]
    fn whole_answers() {
        for (text, status, body) in [
            (
                "HTTP/1.0 200 OK\r\nA: b\r\n\r\nto the end",
                200,
                "to the end",
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nfour, and more",
                200,
                "four",
            ),
            ("HTTP/1.1 404\r\ncontent-length:0\r\n\r\n", 404, ""),
        ] {
            for size in 1..=text.len() {
                let answer = answer(text, size, 10).unwrap();
                assert_eq!(answer.status, status, "{text:?} in {size}");
                assert_eq!(answer.body, body.as_bytes(), "{text:?} in {size}");
            }
        }
    }

    #[test]
    fn headers_are_found_by_name() {
        let text = "HTTP/1.1 200 OK\r\nDate: Thu, 24 Dec 2026 10:30:42 GMT\r\nA:b\r\n\r\nC: d";
        let answer = answer(text, 9, 10).unwrap();
        assert_eq!(answer.header("date"), Some("Thu, 24 Dec 2026 10:30:42 GMT"));
        assert_eq!(answer.header("A"), Some("b"));
        assert_eq!(answer.header("C"), None);
    }

    #[test]
    fn a_moved_page() {
        let from = page("https://a.example/x").unwrap();
        let may = |to: &Page<'_>| to.host.ends_with(".example");
        let read = |text: &str| {
            let mut text = Some(text.as_bytes().to_vec());
            read_head(&mut || Ok(text.take().unwrap_or_default()))
        };
        let next = |status: u16, to: &str| {
            let text = format!(
                "HTTP/1.1 {status} x\r\nTransfer-Encoding: chunked\r\n{to}\r\n\r\n9\r\nsome text"
            );
            next(&from, &read(&text)?, may)
        };
        let there = "https://b.example/y?z=1";
        for status in [301, 302, 303, 307, 308] {
            assert_eq!(
                next(status, &format!("Location: {there}")),
                Ok(Some(there.into()))
            );
        }
        for to in [
            "A: b",
            "Location: /y",
            "Location: b.example/y",
            "Location: http://b.example/y",
            "Location: https://b.example.com/y",
            "Location: https://user@b.example/y",
        ] {
            assert_eq!(next(302, to), Err(why::ANSWER), "{to}");
        }
        // Only when it is moved are chunks passed over.
        assert_eq!(next(200, "A: b"), Err(why::ANSWER));
        let here = read("HTTP/1.1 200 OK\r\nLocation: https://b.example\r\n\r\n");
        assert_eq!(super::next(&from, &here.unwrap(), may), Ok(None));
    }

    #[test]
    fn files_one_after_the_other() {
        // What is given out, with an answer in pieces of `size` bytes.
        let pass = |text: &str, size: usize| {
            let mut pieces = text.as_bytes().chunks(size);
            let more = || Ok(pieces.next().unwrap_or_default().to_vec());
            let mut all = Vec::new();
            let result = pass_on(10, more, &mut |piece| {
                all.extend_from_slice(piece);
                if all.contains(&b'!') { Err(()) } else { Ok(()) }
            });
            result.map(|r| (r, String::from_utf8(all).unwrap()))
        };
        let with = |status: &str, length: &str, content: &str| {
            format!("HTTP/1.1 {status} x\r\nContent-Length: {length}\r\n\r\n{content}")
        };
        for size in [1, 7, 1000] {
            let good = |text: &str, content: &str| {
                assert_eq!(pass(text, size), Ok(((Ok(()), true), content.into())));
            };
            good(&with("200", "4", "four"), "four");
            good(&with("200", "0", ""), "");
            let (stopped, _) = pass(&with("200", "4", "fo!r"), size).unwrap();
            assert_eq!(stopped, (Err(()), false));
            for (text, code) in [
                (with("404", "4", "four"), np::ERR_NOT_FOUND),
                (with("302", "4", "four"), why::ANSWER),
                (with("200", "4", "fou"), why::CUT),
                (with("200", "11", "a"), np::ERR_TOO_LONG),
                ("HTTP/1.1 200 OK\r\n\r\nfour".into(), why::ANSWER),
            ] {
                assert_eq!(pass(&text, size), Err(code), "{text:?} in {size}");
            }
        }
        assert_eq!(pass(&with("200", "4", "fours"), 1000), Err(why::ANSWER));
    }

    #[test]
    fn refused_answers() {
        for (text, code) in [
            ("", why::ANSWER),
            ("HTTP/1.0 200 OK\r\nA: b", why::ANSWER),
            ("SSH-2.0 hello\r\n\r\n", why::ANSWER),
            ("HTTP/1.1 2x0 OK\r\n\r\n", why::ANSWER),
            ("HTTP/1.1 200 OK\r\nno colon\r\n\r\n", why::ANSWER),
            (
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
                why::ANSWER,
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab",
                why::ANSWER,
            ),
            ("HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\n", why::ANSWER),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nshort",
                why::CUT,
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n",
                np::ERR_TOO_LONG,
            ),
            ("HTTP/1.1 200 OK\r\n\r\n11 letters.", np::ERR_TOO_LONG),
        ] {
            for size in [1, 7, 1000] {
                assert_eq!(answer(text, size, 10), Err(code), "{text:?} in {size}");
            }
        }
        let endless = "x".repeat(10 * HEAD_MAX);
        assert_eq!(answer(&endless, 999, 10), Err(why::ANSWER));
    }
}
