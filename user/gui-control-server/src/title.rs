// SPDX-License-Identifier: MIT OR Apache-2.0

use toren_gui_proto::{MAX_TITLE_BYTES, Title};

pub fn sanitize(title: Title) -> Title {
    let mut bytes = [0; MAX_TITLE_BYTES];
    let mut len = 0;
    for ch in title.as_str().chars() {
        if ch.is_control()
            || bidi_control(ch)
            || matches!(ch, '\u{200b}' | '\u{2028}' | '\u{2029}' | '\u{feff}')
        {
            continue;
        }
        len += ch.encode_utf8(&mut bytes[len..]).len();
    }
    Title::new(core::str::from_utf8(&bytes[..len]).expect("retained complete UTF-8 scalars"))
        .expect("filtering preserves the wire byte limit")
}

// Unicode 17.0 UCD PropList.txt, all entries whose property is Bidi_Control.
// https://www.unicode.org/Public/17.0.0/ucd/PropList.txt
fn bidi_control(ch: char) -> bool {
    matches!(ch, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_title_controls_and_retains_joiners_and_language_text() {
        let input = Title::new(concat!(
            "\u{feff}A\u{200b}\0\n\u{007f}\u{0085}\u{2028}\u{2029}",
            "\u{061c}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}",
            "\u{2066}\u{2067}\u{2068}\u{2069}",
            "العربية 👩\u{200d}💻\u{200c}\u{2060}"
        ))
        .unwrap();
        assert_eq!(
            sanitize(input).as_str(),
            "Aالعربية 👩\u{200d}💻\u{200c}\u{2060}"
        );
    }
}
