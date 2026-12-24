// SPDX-License-Identifier: MIT OR Apache-2.0
//! A whole answer of a web server, for programs that want its content.

use crate::Stream;
use alloc::string::String;
use alloc::vec::Vec;
use libtoren::Endpoint;
use toren_net::protocol as np;
use toren_net::web::Page;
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
        let headers = self.head.split("\r\n").skip(1);
        let mut headers = headers.filter_map(|line| line.split_once(':'));
        let named = headers.find(|(other, _)| other.eq_ignore_ascii_case(name));
        named.map(|(_, value)| value.trim())
    }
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
    let mut stream = Stream::open(service, page)?;
    let path = if page.path.is_empty() { "/" } else { page.path };
    // Version 1.0: the server hangs up after its answer, and does not send it in chunks.
    let mut question = ["GET ", path, " HTTP/1.0\r\nHost: ", page.place, "\r\n"].concat();
    if let Some(agent) = agent {
        question += &["User-Agent: ", agent, "\r\n"].concat();
    }
    question += "\r\n";
    stream.send(question.as_bytes())?;
    collect(most, || stream.receive())
}

/// `more` gives the next bytes, none at the end.
fn collect(most: usize, mut more: impl FnMut() -> Result<Vec<u8>, u32>) -> Result<Response, u32> {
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
    let mut body = bytes.split_off(end + 4);
    bytes.truncate(end);
    let head = String::from_utf8(bytes).map_err(|_| why::ANSWER)?;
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

/// The status, and the length of the content if the server says it. `None` for what is not HTTP, and for a content in
/// chunks, which nobody may send to a question in version 1.0.
fn head(bytes: &[u8]) -> Option<(u16, Option<usize>)> {
    let mut lines = core::str::from_utf8(bytes).ok()?.split("\r\n");
    let (version, rest) = lines.next()?.split_once(' ')?;
    let status = rest.get(..3)?;
    if !version.starts_with("HTTP/1.") || !status.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut length = None;
    for line in lines {
        let (name, value) = line.split_once(':')?;
        if name.eq_ignore_ascii_case("content-length") {
            let value: usize = value.trim().parse().ok()?;
            if length.replace(value).is_some_and(|other| other != value) {
                return None;
            }
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            return None;
        }
    }
    Some((status.parse().ok()?, length))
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
