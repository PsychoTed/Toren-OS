// SPDX-License-Identifier: MIT OR Apache-2.0
//! The signed index, and the lists of apps that it names.

use crate::variant::{Items, Value};
use crate::{Checksum, Error, Result};
use alloc::vec::Vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;

/// Flathub's list for one processor is some megabytes.
const LIST_MAX: usize = 64 * 1024 * 1024;
/// The processor that the apps are for.
pub const PROCESSOR: &str = "x86_64";
const BAD: Error = Error::Malformed("list of apps");

/// `summary.idx`, whose signature the caller has checked ([`crate::Keys::check`]).
#[derive(Clone, Copy, Debug)]
pub struct Index<'a>(Value<'a>);

impl<'a> Index<'a> {
    pub fn parse(signed: &'a [u8]) -> Result<Self> {
        let [lists, _] = Value::new("(a{s(ayaaya{sv})}a{sv})", signed).fields()?;
        Ok(Index(lists))
    }

    /// The checksum of a list of apps. `x86_64` has all that run on that processor, and Flathub's `verified-x86_64` only
    /// those whose maker has shown who they are.
    pub fn list(&self, name: &str) -> Result<Option<Checksum>> {
        for list in self.0.items()? {
            let [other, list] = list?.fields()?;
            if other.text()? == name {
                let [checksum, _, _] = list.fields()?;
                return Checksum::from_value(&checksum).map(Some);
            }
        }
        Ok(None)
    }
}

/// Unpacks a list of apps. It is right if [`Summary::parse`] says so.
pub fn unpack(packed: &[u8]) -> Result<Vec<u8>> {
    // Gzip: two bytes for the format, one for the method, one for what else is in front, and six that say nothing.
    let (head, mut rest) = packed.split_first_chunk::<10>().ok_or(BAD)?;
    let [0x1f, 0x8b, 8, extra, ..] = *head else {
        return Err(BAD);
    };
    // A name can be there, up to a zero. Nobody sends the others.
    if extra & 8 != 0 {
        let zero = rest.iter().position(|b| *b == 0).ok_or(BAD)?;
        rest = rest.get(zero.saturating_add(1)..).ok_or(BAD)?;
    }
    if extra & !8 != 0 {
        return Err(BAD);
    }
    decompress_to_vec_with_limit(rest, LIST_MAX).map_err(|_| BAD)
}

/// A list of apps and runtimes, sorted by name.
#[derive(Clone, Copy, Debug)]
pub struct Summary<'a>(Value<'a>);

/// An app or a runtime in a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct App<'a> {
    /// `app/org.gnome.Calculator/x86_64/stable`.
    pub name: &'a str,
    pub commit: Checksum,
    /// How many bytes it takes on the disk, and to fetch. What the server says, so only for showing. 0 if it does not say.
    pub installed: u64,
    pub download: u64,
    /// What [`crate::Manifest`] reads. Empty if it is not there.
    pub manifest: &'a str,
    /// Why nobody looks after it any more.
    pub end_of_life: Option<&'a str>,
}

impl<'a> Summary<'a> {
    pub fn parse(checksum: &Checksum, data: &'a [u8]) -> Result<Self> {
        let list = Value::new("(a(s(taya{sv}))a{sv})", checksum.check(data)?);
        let [apps, _] = list.fields()?;
        Ok(Summary(apps))
    }

    pub fn apps(&self) -> Result<Apps<'a>> {
        self.0.items().map(Apps)
    }

    pub fn find(&self, name: &str) -> Result<Option<App<'a>>> {
        for item in self.0.items()? {
            let item = item?;
            let [other, _] = item.fields()?;
            if other.text()? == name {
                return App::read(&item).map(Some);
            }
        }
        Ok(None)
    }
}

#[derive(Clone)]
pub struct Apps<'a>(Items<'a>);

impl<'a> Iterator for Apps<'a> {
    type Item = Result<App<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|item| App::read(&item?))
    }
}

impl<'a> App<'a> {
    fn read(item: &Value<'a>) -> Result<Self> {
        let [name, about] = item.fields()?;
        let [_, commit, metadata] = about.fields()?;
        let (mut installed, mut download, mut manifest) = (0, 0, "");
        if let Some(data) = metadata.get("xa.data", "(tts)")? {
            let [a, b, text] = data.fields()?;
            (installed, download, manifest) = (a.u64_be()?, b.u64_be()?, text.text()?);
        }
        let end = metadata.get("eol", "s")?;
        Ok(App {
            name: name.text()?,
            commit: Checksum::from_value(&commit)?,
            installed,
            download,
            manifest,
            end_of_life: end.map(|e| e.text()).transpose()?,
        })
    }
}

/// The id in `app/<id>/x86_64/stable`.
pub fn app_id(name: &str) -> Option<&str> {
    let id = name.strip_prefix("app/")?.strip_suffix("/stable")?;
    let id = id.strip_suffix(PROCESSOR)?.strip_suffix('/')?;
    is_name(id).then_some(id)
}

/// Whether it can be the name of a folder: ids and branches have only these characters.
pub fn is_name(text: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
    !text.is_empty() && text.len() < 200 && !text.starts_with('.') && text.bytes().all(allowed)
}
