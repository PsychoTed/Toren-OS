// SPDX-License-Identifier: MIT OR Apache-2.0
//! A minimal JSON writer for `--json` (the kernel shell's conventions, so
//! scripts see the same keys and values):
//! - keys are English `snake_case` and never translated;
//! - sizes are in bytes or carry their unit in the key (`_kib`, `_ms`);
//! - addresses are hex strings (`"0xffff800000000000"`): JSON numbers above
//!   2^53 lose precision in many languages.

use core::fmt::Write;

pub struct Json<'a> {
    out: &'a mut dyn Write,
    /// A value was written in the current container: the next needs a comma.
    comma: bool,
}

impl<'a> Json<'a> {
    pub fn new(out: &'a mut dyn Write) -> Self {
        Json { out, comma: false }
    }

    fn sep(&mut self) {
        if self.comma {
            let _ = self.out.write_char(',');
        }
        self.comma = true;
    }

    pub fn begin_obj(&mut self) -> &mut Self {
        self.sep();
        let _ = self.out.write_char('{');
        self.comma = false;
        self
    }

    pub fn end_obj(&mut self) -> &mut Self {
        let _ = self.out.write_char('}');
        self.comma = true;
        self
    }

    pub fn begin_arr(&mut self) -> &mut Self {
        self.sep();
        let _ = self.out.write_char('[');
        self.comma = false;
        self
    }

    pub fn end_arr(&mut self) -> &mut Self {
        let _ = self.out.write_char(']');
        self.comma = true;
        self
    }

    /// A key in an object; exactly one value follows.
    pub fn key(&mut self, k: &str) -> &mut Self {
        self.sep();
        self.escaped(k);
        let _ = self.out.write_char(':');
        self.comma = false;
        self
    }

    pub fn str(&mut self, v: &str) -> &mut Self {
        self.sep();
        self.escaped(v);
        self
    }

    pub fn u64(&mut self, v: u64) -> &mut Self {
        self.sep();
        let _ = write!(self.out, "{v}");
        self
    }

    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.sep();
        let _ = self.out.write_str(if v { "true" } else { "false" });
        self
    }

    pub fn null(&mut self) -> &mut Self {
        self.sep();
        let _ = self.out.write_str("null");
        self
    }

    /// An address or another large number, as a hex string.
    pub fn hex(&mut self, v: u64) -> &mut Self {
        self.sep();
        let _ = write!(self.out, "\"{v:#x}\"");
        self
    }

    pub fn field_str(&mut self, k: &str, v: &str) -> &mut Self {
        self.key(k).str(v)
    }

    pub fn field_u64(&mut self, k: &str, v: u64) -> &mut Self {
        self.key(k).u64(v)
    }

    pub fn field_bool(&mut self, k: &str, v: bool) -> &mut Self {
        self.key(k).bool(v)
    }

    pub fn field_hex(&mut self, k: &str, v: u64) -> &mut Self {
        self.key(k).hex(v)
    }

    /// A quoted string (RFC 8259): `"`, `\` and control characters escaped.
    fn escaped(&mut self, s: &str) {
        let _ = self.out.write_char('"');
        for c in s.chars() {
            let _ = match c {
                '"' => self.out.write_str("\\\""),
                '\\' => self.out.write_str("\\\\"),
                '\n' => self.out.write_str("\\n"),
                '\r' => self.out.write_str("\\r"),
                '\t' => self.out.write_str("\\t"),
                c if (c as u32) < 0x20 => write!(self.out, "\\u{:04x}", c as u32),
                c => self.out.write_char(c),
            };
        }
        let _ = self.out.write_char('"');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_nested_values_with_commas_and_escapes() {
        let mut s = String::new();
        let mut j = Json::new(&mut s);
        j.begin_obj()
            .field_u64("a", 1)
            .field_str("b", "x\"\n\u{1}")
            .key("c")
            .begin_arr()
            .u64(2)
            .null()
            .bool(true)
            .end_arr()
            .field_hex("d", 255)
            .end_obj();
        assert_eq!(
            s,
            r#"{"a":1,"b":"x\"\n\u0001","c":[2,null,true],"d":"0xff"}"#
        );
    }
}
