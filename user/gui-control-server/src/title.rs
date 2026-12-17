// SPDX-License-Identifier: MIT OR Apache-2.0

use toren_gui_proto::{MAX_TITLE_BYTES, Title};

const ZWNJ: char = '\u{200c}';
const ZWJ: char = '\u{200d}';
const BLACK_FLAG: char = '\u{1f3f4}';

// The only RGI emoji tag sequences (Unicode emoji-sequences.txt, RGI_Emoji_Tag_Sequence):
// U+1F3F4 followed by these tag spellings of "gbeng", "gbsct", "gbwls" and CANCEL TAG.
const RGI_FLAG_TAGS: [&str; 3] = [
    "\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}",
    "\u{e0067}\u{e0062}\u{e0073}\u{e0063}\u{e0074}\u{e007f}",
    "\u{e0067}\u{e0062}\u{e0077}\u{e006c}\u{e0073}\u{e007f}",
];

/// Removes characters that draw nothing (or reorder text) from a client's window title, so two
/// titles that look the same are the same string. Kept on purpose: ZWJ/ZWNJ between visible
/// characters (emoji sequences, Indic and Arabic shaping), VS15/VS16 after a character, Mongolian
/// variation selectors after a Mongolian letter, and the three RGI subdivision flags.
pub fn sanitize(title: Title) -> Title {
    let mut out = Out::default();
    let mut prev: Option<char> = None;
    let mut rest = title.as_str();
    while let Some(ch) = rest.chars().next() {
        rest = &rest[ch.len_utf8()..];
        if ch == BLACK_FLAG
            && let Some(tags) = RGI_FLAG_TAGS.iter().find(|tags| rest.starts_with(**tags))
        {
            out.push_str(ch.encode_utf8(&mut [0; 4]));
            out.push_str(tags);
            rest = &rest[tags.len()..];
            prev = Some(BLACK_FLAG);
            continue;
        }
        if keep(ch, prev) {
            out.push_str(ch.encode_utf8(&mut [0; 4]));
            prev = Some(ch);
        }
    }
    // A joiner with nothing after it joins nothing; it also hides that a client cut a grapheme.
    while out.as_str().ends_with([ZWJ, ZWNJ]) {
        out.len -= ZWJ.len_utf8();
    }
    Title::new(out.as_str()).expect("filtering preserves the wire byte limit")
}

fn keep(ch: char, prev: Option<char>) -> bool {
    match ch {
        ZWJ | ZWNJ => prev.is_some_and(|p| !matches!(p, ZWJ | ZWNJ)),
        '\u{fe0e}' | '\u{fe0f}' => prev.is_some_and(|p| !default_ignorable(p)),
        '\u{180b}'..='\u{180f}' => prev.is_some_and(mongolian_letter),
        '\u{2028}' | '\u{2029}' => false,
        _ => !ch.is_control() && !default_ignorable(ch),
    }
}

// Unicode 16.0 DerivedCoreProperties.txt, Default_Ignorable_Code_Point (unchanged in 17.0). It
// includes every Bidi_Control character (U+061C, U+200E-200F, U+202A-202E, U+2066-2069).
// https://www.unicode.org/Public/16.0.0/ucd/DerivedCoreProperties.txt
fn default_ignorable(ch: char) -> bool {
    matches!(
        ch,
        '\u{00ad}'
            | '\u{034f}'
            | '\u{061c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fff8}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

fn mongolian_letter(ch: char) -> bool {
    matches!(ch, '\u{1820}'..='\u{1878}' | '\u{1880}'..='\u{18aa}')
}

struct Out {
    bytes: [u8; MAX_TITLE_BYTES],
    len: usize,
}

impl Default for Out {
    fn default() -> Self {
        Self {
            bytes: [0; MAX_TITLE_BYTES],
            len: 0,
        }
    }
}

impl Out {
    // Output is a subsequence of a title that already fits MAX_TITLE_BYTES, so this cannot overflow.
    fn push_str(&mut self, s: &str) {
        self.bytes[self.len..self.len + s.len()].copy_from_slice(s.as_bytes());
        self.len += s.len();
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).expect("retained complete UTF-8 scalars")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(text: &str) -> Title {
        sanitize(Title::new(text).unwrap())
    }

    #[test]
    fn strips_title_controls_and_retains_joiners_and_language_text() {
        // U+2060 (word joiner) used to be kept here. It is Default_Ignorable and draws nothing, so
        // it is now stripped like U+200B (GUI-057). ZWJ/ZWNJ between visible characters stay.
        let input = Title::new(concat!(
            "\u{feff}A\u{200b}\0\n\u{007f}\u{0085}\u{2028}\u{2029}",
            "\u{061c}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}",
            "\u{2066}\u{2067}\u{2068}\u{2069}",
            "العربية 👩\u{200d}💻\u{200c}\u{2060}x"
        ))
        .unwrap();
        assert_eq!(sanitize(input).as_str(), "Aالعربية 👩\u{200d}💻\u{200c}x");
    }

    #[test]
    fn strips_soft_hyphen_and_invisible_operators() {
        assert_eq!(clean("pay\u{00ad}pal").as_str(), "paypal");
        assert_eq!(
            clean("a\u{2060}b\u{2061}c\u{2062}d\u{2063}e\u{2064}f").as_str(),
            "abcdef"
        );
    }

    #[test]
    fn strips_remaining_default_ignorables() {
        assert_eq!(
            clean("a\u{034f}b\u{115f}\u{1160}c\u{3164}d\u{ffa0}e\u{17b4}f\u{206a}g\u{fff0}h")
                .as_str(),
            "abcdefgh"
        );
        assert_eq!(
            clean("a\u{1bca0}b\u{1d173}c\u{fe00}d\u{e0100}e").as_str(),
            "abcde"
        );
    }

    #[test]
    fn strips_tag_characters_outside_rgi_flags() {
        assert_eq!(
            clean("a\u{e0001}\u{e0065}\u{e006e}b\u{e007f}c").as_str(),
            "abc"
        );
        // An unknown tag spelling after the black flag would draw as a plain flag.
        assert_eq!(
            clean("\u{1f3f4}\u{e0075}\u{e0073}\u{e0074}\u{e0078}\u{e007f}").as_str(),
            "\u{1f3f4}"
        );
    }

    #[test]
    fn keeps_rgi_subdivision_flags() {
        for tags in RGI_FLAG_TAGS {
            let mut text = [0u8; 32];
            let len = BLACK_FLAG.encode_utf8(&mut text).len();
            text[len..len + tags.len()].copy_from_slice(tags.as_bytes());
            let flag = core::str::from_utf8(&text[..len + tags.len()]).unwrap();
            assert_eq!(clean(flag).as_str(), flag);
        }
    }

    #[test]
    fn keeps_emoji_presentation_selectors_after_a_character_only() {
        assert_eq!(clean("\u{2764}\u{fe0f}").as_str(), "\u{2764}\u{fe0f}");
        assert_eq!(clean("\u{263a}\u{fe0e}").as_str(), "\u{263a}\u{fe0e}");
        assert_eq!(clean("\u{fe0f}a").as_str(), "a");
        assert_eq!(clean("a\u{200b}\u{fe0f}").as_str(), "a\u{fe0f}");
    }

    #[test]
    fn keeps_mongolian_variation_selectors_after_mongolian_letters_only() {
        assert_eq!(clean("\u{1820}\u{180b}").as_str(), "\u{1820}\u{180b}");
        assert_eq!(
            clean("\u{1828}\u{180e}\u{1820}").as_str(),
            "\u{1828}\u{180e}\u{1820}"
        );
        assert_eq!(clean("a\u{180b}b\u{180e}c").as_str(), "abc");
    }

    #[test]
    fn drops_dangling_or_repeated_joiners() {
        assert_eq!(clean("\u{200d}a").as_str(), "a");
        assert_eq!(clean("👩\u{200d}").as_str(), "👩");
        assert_eq!(clean("a\u{200c}\u{200d}").as_str(), "a");
        assert_eq!(clean("a\u{200d}\u{200d}b").as_str(), "a\u{200d}b");
    }
}
