//! Minimal JSON-skrivare för `--json` i skalet och för händelseloggen.
//!
//! Skriver direkt till en `fmt::Write` (konsolen eller en sträng), utan
//! mellanliggande träd och utan beroenden. Bara det som behövs: objekt,
//! listor, strängar, heltal och sanningsvärden.
//!
//! Metoderna är `inline(never)`: annars kopieras de in i varje kommando och
//! kärnan växer med flera KiB (mätt med resursbudgeten).
//!
//! Konventioner (stabila, skript ska kunna lita på dem):
//! - Nycklar är engelska `snake_case` och översätts aldrig.
//! - Storlekar anges i byte eller med enheten i nyckeln (`_kib`, `_ms`).
//! - Adresser är strängar i hex (`"0xffff800000000000"`), eftersom JSON-tal
//!   över 2^53 tappar precision i många språk (t.ex. JavaScript).

use core::fmt::Write;

pub struct Json<'a> {
    /// Ett enda `dyn`-mål i stället för generiskt: en kopia av koden i kärnan,
    /// oavsett hur många mål (konsol, serieport, sträng) som används.
    out: &'a mut dyn Write,
    /// Ett värde har skrivits i den aktuella behållaren: nästa behöver komma.
    comma: bool,
}

impl<'a> Json<'a> {
    pub fn new(out: &'a mut dyn Write) -> Self {
        Json { out, comma: false }
    }

    #[inline(never)]
    fn sep(&mut self) {
        if self.comma {
            let _ = self.out.write_char(',');
        }
        self.comma = true;
    }

    #[inline(never)]
    pub fn begin_obj(&mut self) -> &mut Self {
        self.sep();
        let _ = self.out.write_char('{');
        self.comma = false;
        self
    }

    #[inline(never)]
    pub fn end_obj(&mut self) -> &mut Self {
        let _ = self.out.write_char('}');
        self.comma = true;
        self
    }

    #[cfg(feature = "test-support")]
    #[inline(never)]
    pub fn begin_arr(&mut self) -> &mut Self {
        self.sep();
        let _ = self.out.write_char('[');
        self.comma = false;
        self
    }

    #[cfg(feature = "test-support")]
    #[inline(never)]
    pub fn end_arr(&mut self) -> &mut Self {
        let _ = self.out.write_char(']');
        self.comma = true;
        self
    }

    /// Nyckel i ett objekt. Följs av exakt ett värde.
    #[inline(never)]
    pub fn key(&mut self, k: &str) -> &mut Self {
        self.sep();
        self.write_escaped(k);
        let _ = self.out.write_char(':');
        self.comma = false;
        self
    }

    #[inline(never)]
    pub fn str(&mut self, v: &str) -> &mut Self {
        self.sep();
        self.write_escaped(v);
        self
    }

    #[inline(never)]
    pub fn u64(&mut self, v: u64) -> &mut Self {
        self.sep();
        let _ = write!(self.out, "{}", v);
        self
    }

    #[cfg(feature = "test-support")]
    #[inline(never)]
    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.sep();
        let _ = self.out.write_str(if v { "true" } else { "false" });
        self
    }

    #[cfg(feature = "selftest")]
    #[inline(never)]
    pub fn null(&mut self) -> &mut Self {
        self.sep();
        let _ = self.out.write_str("null");
        self
    }

    /// Adress eller annat stort tal som hex-sträng.
    #[inline(never)]
    pub fn hex(&mut self, v: u64) -> &mut Self {
        self.sep();
        let _ = write!(self.out, "\"{:#x}\"", v);
        self
    }

    // Bekvämlighet: nyckel + värde.
    pub fn field_str(&mut self, k: &str, v: &str) -> &mut Self {
        self.key(k).str(v)
    }
    pub fn field_u64(&mut self, k: &str, v: u64) -> &mut Self {
        self.key(k).u64(v)
    }
    #[cfg(feature = "test-support")]
    pub fn field_bool(&mut self, k: &str, v: bool) -> &mut Self {
        self.key(k).bool(v)
    }

    /// Sträng med citattecken, enligt RFC 8259: `"` `\` och styrtecken escapas.
    #[inline(never)]
    fn write_escaped(&mut self, s: &str) {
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

/// Skriver till konsolen (skärm och serieport), utan färgkoder.
#[cfg(feature = "test-support")]
pub struct Console;

#[cfg(feature = "test-support")]
impl Write for Console {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        crate::print!("{}", s);
        Ok(())
    }
}

/// Skriv ett JSON-värde till konsolen, följt av radbrytning.
#[cfg(feature = "test-support")]
pub fn print(f: &mut dyn FnMut(&mut Json)) {
    let mut out = Console;
    f(&mut Json::new(&mut out));
    crate::println!();
}
