// SPDX-License-Identifier: MIT OR Apache-2.0
//! File names and bounded diagnostics on the general settings endpoint.
use super::{BUFFER, Client, ClientError, Key, Request, Theme, header, packet};
use libtoren::{Deadline, Error, Message};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ThemeId([u8; 32]);
impl ThemeId {
    pub fn new(id: &str) -> Option<Self> {
        if !(1..=32).contains(&id.len())
            || !id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            || Theme::ALL.iter().any(|t| t.name() == id)
        {
            return None;
        }
        let mut bytes = [0; 32];
        bytes[..id.len()].copy_from_slice(id.as_bytes());
        Some(Self(bytes))
    }
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.0)
            .unwrap()
            .trim_end_matches('\0')
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemeOp {
    Check,
    Apply,
    Export(Option<Theme>),
}
impl ThemeOp {
    pub(super) fn code(self) -> u8 {
        match self {
            Self::Check => 0,
            Self::Apply => 1,
            Self::Export(None) => 2,
            Self::Export(Some(t)) => 3 + t as u8,
        }
    }
    pub(super) fn decode(n: u8) -> Option<Self> {
        Some(match n {
            0 => Self::Check,
            1 => Self::Apply,
            2 => Self::Export(None),
            3..=5 => Self::Export(Some(Theme::from_raw(n - 3))),
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum ThemeResult {
    Ok,
    Missing,
    Exists,
    Storage,
    Invalid,
    Contrast,
    Reserved,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ThemeReport {
    pub result: ThemeResult,
    pub line: u32,
    /// Resulting corner radius and glass opacity, when clamped.
    pub clamped: [Option<u8>; 2],
    pub failed: u32,
    pub unused: u8,
}
pub const RESERVED_FIELDS: [(&str, &str); 4] = [
    ("shape", "panel_height"),
    ("wallpaper", "kind"),
    ("wallpaper", "top"),
    ("wallpaper", "bottom"),
];
impl ThemeReport {
    pub fn new(result: ThemeResult) -> Self {
        Self {
            result,
            line: 0,
            clamped: [None; 2],
            failed: 0,
            unused: 0,
        }
    }
    pub fn write(self, buf: &mut [u8; BUFFER]) -> Result<usize, Error> {
        buf[16] = self.result as u8;
        buf[17..21].copy_from_slice(&self.line.to_le_bytes());
        buf[21..23].copy_from_slice(&self.clamped.map(|v| v.unwrap_or(255)));
        buf[23..27].copy_from_slice(&self.failed.to_le_bytes());
        buf[27] = self.unused;
        header(buf, 10, 12)
    }
    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let p = packet(bytes)?;
        if p.op != 10 || p.payload.len() != 12 {
            return Err(Error::InvalidArgument);
        }
        let b = p.payload;
        use ThemeResult::*;
        let result = *[Ok, Missing, Exists, Storage, Invalid, Contrast, Reserved]
            .get(b[0] as usize)
            .ok_or(Error::InvalidArgument)?;
        Result::Ok(Self {
            result,
            line: u32::from_le_bytes(b[1..5].try_into().unwrap()),
            clamped: [b[5], b[6]].map(|v| (v != 255).then_some(v)),
            unused: b[11],
            failed: u32::from_le_bytes(b[7..11].try_into().unwrap()),
        })
    }
    pub fn failures(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        (0..24)
            .filter(move |i| self.failed & (1 << i) != 0)
            .map(|i| {
                let role = |n: usize| {
                    Key::ALL[Key::OverrideBackground as usize + n]
                        .name()
                        .rsplit('.')
                        .next()
                        .unwrap()
                };
                (
                    if i / 3 == 7 {
                        "menu_hint"
                    } else {
                        role(3 + i / 3)
                    },
                    role(i % 3),
                )
            })
    }
}
impl Client {
    pub fn theme_file(
        self,
        op: ThemeOp,
        id: ThemeId,
        deadline: Deadline,
    ) -> Result<ThemeReport, ClientError> {
        let mut bytes = [0; BUFFER];
        let len = Request::ThemeFile(op, id).write(&mut bytes)?;
        let mut msg = Message::new(&mut bytes)?;
        msg.set_len(len)?;
        self.0.call(&mut msg, deadline)?;
        if msg.caps().next().is_some() {
            for h in msg.caps() {
                let _ = h.close();
            }
            return Err(Error::InvalidArgument.into());
        }
        Ok(ThemeReport::decode(msg.bytes())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Authority;
    #[test]
    fn bounded_names_and_general_authority_only() {
        for bad in [
            "",
            "../file",
            "x.conf",
            "a/b",
            "a\0",
            "day",
            "å",
            "A",
            &"x".repeat(33),
        ] {
            assert!(ThemeId::new(bad).is_none());
        }
        let mut bytes = [0; BUFFER];
        for op in [
            ThemeOp::Check,
            ThemeOp::Apply,
            ThemeOp::Export(None),
            ThemeOp::Export(Some(Theme::Day)),
        ] {
            let req = Request::ThemeFile(op, ThemeId::new("my-1").unwrap());
            let n = req.write(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..n]), Ok(req));
            assert!(req.authorize(Authority::Read).is_err());
            assert!(req.authorize(Authority::Desktop).is_err());
            assert!(req.authorize(Authority::General).is_ok());
            bytes[17] = b'/';
            assert!(Request::decode(&bytes[..n]).is_err());
        }
        let r = ThemeReport {
            result: ThemeResult::Contrast,
            failed: 1,
            unused: 3,
            line: 3,
            clamped: [Some(0), None],
        };
        let n = r.write(&mut bytes).unwrap();
        assert_eq!(ThemeReport::decode(&bytes[..n]), Ok(r));
        assert_eq!(r.failures().next(), Some(("text", "background")));
    }
}
