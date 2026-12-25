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
    Delete,
    Replace,
    Check,
    Apply,
    /// Show the theme for a moment (`TRIAL_NS`) without saving it.
    Try,
    Export(Option<Theme>),
}
impl ThemeOp {
    pub(super) fn code(self) -> u8 {
        match self {
            Self::Delete => 6,
            Self::Replace => 7,
            Self::Check => 0,
            Self::Apply => 1,
            Self::Try => 8,
            Self::Export(None) => 2,
            Self::Export(Some(t)) => 3 + t as u8,
        }
    }
    pub(super) fn decode(n: u8) -> Option<Self> {
        Some(match n {
            6 => Self::Delete,
            7 => Self::Replace,
            0 => Self::Check,
            1 => Self::Apply,
            8 => Self::Try,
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
    Full,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ThemeReport {
    pub result: ThemeResult,
    pub line: u32,
    /// Resulting corner radius, glass opacity and reserved panel height, when clamped.
    pub clamped: [Option<u8>; 3],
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
            clamped: [None; 3],
            failed: 0,
            unused: 0,
        }
    }
    pub fn write(self, buf: &mut [u8; BUFFER]) -> Result<usize, Error> {
        buf[16] = self.result as u8;
        buf[17..21].copy_from_slice(&self.line.to_le_bytes());
        buf[21] = self.clamped[0].unwrap_or(255);
        buf[22] = self.clamped[1].unwrap_or(255);
        buf[23..27].copy_from_slice(&self.failed.to_le_bytes());
        buf[27] = self.unused;
        // Keep ordinary replies byte-compatible with the original report.
        if let Some(height) = self.clamped[2] {
            buf[28] = height;
            header(buf, 10, 13)
        } else {
            header(buf, 10, 12)
        }
    }
    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let p = packet(bytes)?;
        if p.op != 10 || !matches!(p.payload.len(), 12 | 13) {
            return Err(Error::InvalidArgument);
        }
        let b = p.payload;
        use ThemeResult::*;
        let result = *[
            Ok, Missing, Exists, Storage, Invalid, Contrast, Reserved, Full,
        ]
        .get(b[0] as usize)
        .ok_or(Error::InvalidArgument)?;
        Result::Ok(Self {
            result,
            line: u32::from_le_bytes(b[1..5].try_into().unwrap()),
            clamped: [b[5], b[6], b.get(12).copied().unwrap_or(255)]
                .map(|v| (v != 255).then_some(v)),
            unused: b[11],
            failed: u32::from_le_bytes(b[7..11].try_into().unwrap()),
        })
    }
    pub fn failures(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        (0..31usize)
            .filter(move |i| self.failed & (1 << i) != 0)
            .map(|i| {
                if let Some(ink) = i.checked_sub(24) {
                    let name = |n: usize| {
                        let name = Key::ALL[Key::TerminalBackground as usize + n].name();
                        name.strip_prefix("theme.").unwrap()
                    };
                    return (name(1 + ink), name(0));
                }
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

pub const MAX_THEMES: usize = 8;

/// A directory cursor counts raw entries so skipped files still advance it.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct ThemePage {
    pub next: u32,
    pub ids: [Option<ThemeId>; 4],
}
impl ThemePage {
    pub fn write(&self, buf: &mut [u8; BUFFER]) -> Result<usize, Error> {
        buf[16..20].copy_from_slice(&self.next.to_le_bytes());
        let mut end = 20;
        for id in self.ids.iter().flatten() {
            let name = id.name().as_bytes();
            buf[end] = name.len() as u8;
            end += 1;
            buf[end..end + name.len()].copy_from_slice(name);
            end += name.len();
        }
        header(buf, 12, end - 16)
    }
    fn decode(bytes: &[u8], start: u32) -> Result<Self, Error> {
        let p = packet(bytes)?;
        let bad = Error::InvalidArgument;
        if p.op != 12 {
            return Err(bad);
        }
        let mut data = p.payload;
        let next = super::word(&mut data).ok_or(bad)?;
        if next != 0 && next <= start {
            return Err(bad);
        }
        let mut page = Self {
            next,
            ..Self::default()
        };
        for slot in &mut page.ids {
            if data.is_empty() {
                break;
            }
            let n = data[0] as usize;
            data = &data[1..];
            let name = core::str::from_utf8(data.split_off(..n).ok_or(bad)?).map_err(|_| bad)?;
            *slot = Some(ThemeId::new(name).ok_or(bad)?);
        }
        if !data.is_empty() {
            return Err(bad);
        }
        Ok(page)
    }
}
impl Client {
    pub fn theme_list(self, start: u32, deadline: Deadline) -> Result<ThemePage, ClientError> {
        self.theme_call(Request::ThemeList(start), deadline, |b| {
            ThemePage::decode(b, start)
        })
    }

    /// Store a validated candidate under a fresh ID without applying it.
    /// The server independently checks the numeric record and enforces the quota.
    pub fn import_theme(
        self,
        id: ThemeId,
        candidate: &super::reader::Candidate,
        deadline: Deadline,
    ) -> Result<ThemeReport, ClientError> {
        self.theme_call(
            Request::ImportTheme(id, candidate.record()),
            deadline,
            ThemeReport::decode,
        )
    }

    pub fn theme_file(
        self,
        op: ThemeOp,
        id: ThemeId,
        deadline: Deadline,
    ) -> Result<ThemeReport, ClientError> {
        self.theme_call(Request::ThemeFile(op, id), deadline, ThemeReport::decode)
    }
    fn theme_call<T>(
        self,
        request: Request,
        deadline: Deadline,
        decode: impl FnOnce(&[u8]) -> Result<T, Error>,
    ) -> Result<T, ClientError> {
        let mut bytes = [0; BUFFER];
        let len = request.write(&mut bytes)?;
        let mut msg = Message::new(&mut bytes)?;
        msg.set_len(len)?;
        self.0.call(&mut msg, deadline)?;
        if msg.caps().next().is_some() {
            for h in msg.caps() {
                let _ = h.close();
            }
            return Err(Error::InvalidArgument.into());
        }
        Ok(decode(msg.bytes())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Authority;
    #[test]
    fn import_needs_its_authority_and_a_fixed_size() {
        let mut buf = [0; BUFFER];
        let id = ThemeId::new("sample").unwrap();
        let req = Request::ImportTheme(id, crate::reader::encode(&crate::defaults(), None));
        let n = req.write(&mut buf).unwrap();
        assert_eq!(Request::decode(&buf[..n]), Ok(req));
        for authority in [Authority::Desktop, Authority::Read] {
            assert!(req.authorize(authority).is_err());
        }
        assert!(req.authorize(Authority::General).is_ok());
        assert!(req.authorize(Authority::Import).is_ok());
        // Besides lists and trials (trial.rs) the import endpoint does nothing
        // else, not even read.
        let value = Key::Theme.default_value();
        for other in [
            Request::Snapshot,
            Request::ResetTheme,
            Request::ThemeFile(ThemeOp::Apply, id),
            Request::ThemeFile(ThemeOp::Replace, id),
            Request::Get(Key::Theme),
            Request::Set(value),
            Request::SetBatch(crate::Batch::new(&[value]).unwrap()),
            Request::Watch { after: 0, until: 1 },
        ] {
            assert!(other.authorize(Authority::Import).is_err(), "{other:?}");
        }
        buf[16 + crate::reader::SIZE] = b'/';
        assert!(Request::decode(&buf[..n]).is_err());
    }
    #[test]
    fn pages_are_bounded_and_advance() {
        let mut buf = [0; BUFFER];
        let req = Request::ThemeList(3);
        let n = req.write(&mut buf).unwrap();
        assert_eq!(Request::decode(&buf[..n]), Ok(req));
        assert!(req.authorize(Authority::Read).is_err());
        assert!(req.authorize(Authority::Desktop).is_err());
        let page = ThemePage {
            next: 7,
            ids: [ThemeId::new(&"a".repeat(32)); 4],
        };
        let n = page.write(&mut buf).unwrap();
        assert_eq!(ThemePage::decode(&buf[..n], 3), Ok(page));
        assert!(ThemePage::decode(&buf[..n], 7).is_err());
        assert!(ThemePage::decode(&buf[..n - 1], 3).is_err());
        buf[21] = b'/';
        assert!(ThemePage::decode(&buf[..n], 3).is_err());
    }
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
            ThemeOp::Delete,
            ThemeOp::Replace,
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
            clamped: [Some(0), None, Some(64)],
        };
        let n = r.write(&mut bytes).unwrap();
        assert_eq!(ThemeReport::decode(&bytes[..n]), Ok(r));
        assert_eq!(r.failures().next(), Some(("text", "background")));
        let ends = ThemeReport {
            failed: 1 << 24 | 1 << 30,
            ..r
        };
        assert!(ends.failures().eq([
            ("terminal.text", "terminal.background"),
            ("terminal.error", "terminal.background"),
        ]));
    }
}
