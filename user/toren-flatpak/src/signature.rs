// SPDX-License-Identifier: MIT OR Apache-2.0
//! OpenPGP signatures (RFC 9580), as far as repositories use them: RSA with SHA-2, in version 4.

use crate::variant::Value;
use crate::{Error, Result};
use alloc::vec;
use alloc::vec::Vec;
use rsa::{BoxedUint, Pkcs1v15Sign, PublicKey};
use sha2::{Digest, Sha256, Sha384, Sha512};

const BAD: Error = Error::Malformed("signature");
const PUBLIC_KEY: u8 = 6;
const PUBLIC_SUBKEY: u8 = 14;
const SIGNATURE: u8 = 2;
const RSA: u8 = 1;
const VERSION: u8 = 4;
/// A signature of a file as it is, not of a text or of another key.
const OF_BYTES: u8 = 0;
const SIZES: core::ops::RangeInclusive<usize> = 256..=512;

/// The keys that a repository may sign with. They are part of Toren: whoever puts them there has compared them with what
/// the repository's owner says, so a key's own signatures and dates are not looked at. A repository that gets a new key needs
/// a new Toren.
pub struct Keys(Vec<(PublicKey, usize)>);

/// One packet: its kind, its content and what comes after.
fn packet(data: &[u8]) -> Result<(u8, &[u8], &[u8])> {
    let (first, rest) = data.split_first().ok_or(BAD)?;
    let (kind, (len, rest)) = match first {
        0xc0.. => (first & 0x3f, length(rest)?),
        0x80..=0xbf => {
            let size = match first & 3 {
                0 => 1,
                1 => 2,
                2 => 4,
                // Until the end of the file.
                _ => return Err(BAD),
            };
            let (len, rest) = rest.split_at_checked(size).ok_or(BAD)?;
            (first >> 2 & 0xf, (big(len), rest))
        }
        _ => return Err(BAD),
    };
    let (content, rest) = rest.split_at_checked(len).ok_or(BAD)?;
    Ok((kind, content, rest))
}

/// At most four bytes.
fn big(bytes: &[u8]) -> usize {
    let add = |number: usize, byte: &u8| number << 8 | usize::from(*byte);
    bytes.iter().fold(0, add)
}

fn length(data: &[u8]) -> Result<(usize, &[u8])> {
    match data {
        [len @ 0..=191, rest @ ..] => Ok((usize::from(*len), rest)),
        [a @ 192..=223, b, rest @ ..] => {
            let high = usize::from(*a).saturating_sub(192) << 8;
            let len = high.saturating_add(usize::from(*b)).saturating_add(192);
            Ok((len, rest))
        }
        [255, a, b, c, d, rest @ ..] => Ok((big(&[*a, *b, *c, *d]), rest)),
        // In pieces: only for data that is not finished yet.
        _ => Err(BAD),
    }
}

/// A number with its length in bits before it.
fn number(data: &[u8]) -> Result<(&[u8], &[u8])> {
    let (bits, rest) = data.split_first_chunk().ok_or(BAD)?;
    let len = usize::from(u16::from_be_bytes(*bits)).div_ceil(8);
    rest.split_at_checked(len).ok_or(BAD)
}

fn key(content: &[u8]) -> Result<Option<(PublicKey, usize)>> {
    let [VERSION, _, _, _, _, RSA, numbers @ ..] = content else {
        return Ok(None);
    };
    let (modulus, rest) = number(numbers)?;
    let (exponent, _) = number(rest)?;
    if !SIZES.contains(&modulus.len()) {
        return Ok(None);
    }
    let read = |bytes| BoxedUint::from_be_slice_vartime(bytes);
    let key = PublicKey::new(read(modulus), read(exponent)).map_err(|_| BAD)?;
    Ok(Some((key, modulus.len())))
}

impl Keys {
    /// From what `gpg --export` writes.
    pub fn parse(mut file: &[u8]) -> Result<Self> {
        let mut keys = Vec::new();
        while !file.is_empty() {
            let (kind, content, rest) = packet(file)?;
            if matches!(kind, PUBLIC_KEY | PUBLIC_SUBKEY) {
                keys.extend(key(content)?);
            }
            file = rest;
        }
        Ok(Keys(keys))
    }

    /// `data`, if one of the signatures in `file` is for it and by one of the keys. `file` is what a repository has beside
    /// a signed file, `summary.idx.sig`. With it comes when it was signed. Times are in seconds since 1970. An old file is
    /// still rightly signed, so the caller refuses one that is older than the last one it saw.
    pub fn check<'a>(&self, data: &'a [u8], file: &[u8], now: u64) -> Result<(&'a [u8], u64)> {
        let signatures = Value::new("a{sv}", file).get("ostree.gpgsigs", "aay")?;
        for signature in signatures.ok_or(Error::Signature)?.items()? {
            let mut packets = signature?.bytes()?;
            // One that we cannot read may be by somebody else.
            while let Ok((kind, content, rest)) = packet(packets) {
                if kind == SIGNATURE
                    && let Some(made) = self.made(data, content, now)
                {
                    return Ok((data, made));
                }
                packets = rest;
            }
        }
        Err(Error::Signature)
    }

    /// When the signature was made, if it is right.
    fn made(&self, data: &[u8], signature: &[u8], now: u64) -> Option<u64> {
        let [VERSION, OF_BYTES, RSA, hash, a, b, rest @ ..] = signature else {
            return None;
        };
        let signed = usize::from(u16::from_be_bytes([*a, *b]));
        let (facts, rest) = rest.split_at_checked(signed)?;
        let made = made(facts, now)?;
        // What is not signed says who made it, and all keys are tried anyway.
        let (len, rest) = rest.split_first_chunk()?;
        let rest = rest.get(usize::from(u16::from_be_bytes(*len))..)?;
        // Two bytes of the hash, for the impatient.
        let (value, []) = number(rest.get(2..)?).ok()? else {
            return None;
        };

        let head_len = signed.checked_add(6)?;
        let head = signature.get(..head_len)?;
        let end = u32::try_from(head_len).ok()?.to_be_bytes();
        let parts = [data, head, &[VERSION, 0xff], &end];
        let (scheme, hash) = match hash {
            8 => (Pkcs1v15Sign::new::<Sha256>(), digest::<Sha256>(parts)),
            9 => (Pkcs1v15Sign::new::<Sha384>(), digest::<Sha384>(parts)),
            10 => (Pkcs1v15Sign::new::<Sha512>(), digest::<Sha512>(parts)),
            _ => return None,
        };
        let by = |(key, size): &(PublicKey, usize)| {
            // Zeros at the front are left out in the file.
            let Some(zeros) = size.checked_sub(value.len()) else {
                return false;
            };
            let mut whole = vec![0; zeros];
            whole.extend_from_slice(value);
            key.verify(scheme.clone(), &hash, &whole).is_ok()
        };
        self.0.iter().any(by).then_some(made)
    }
}

fn digest<D: Digest>(parts: [&[u8]; 4]) -> Vec<u8> {
    let mut hasher = D::new();
    parts.iter().for_each(|part| hasher.update(part));
    hasher.finalize().to_vec()
}

/// When the signature was made, if the signed facts can be read and allow it to be used now.
fn made(mut facts: &[u8], now: u64) -> Option<u64> {
    const MADE: u8 = 2;
    const EXPIRES_AFTER: u8 = 3;
    const KNOWN: [u8; 6] = [MADE, EXPIRES_AFTER, 16, 20, 28, 33];
    let (mut made, mut lasts) = (None, 0);
    while !facts.is_empty() {
        let (len, rest) = length(facts).ok()?;
        let (fact, rest) = rest.split_at_checked(len)?;
        let (kind, value) = fact.split_first()?;
        let seconds = || value.try_into().ok().map(u32::from_be_bytes).map(u64::from);
        match kind & 0x7f {
            MADE => made = Some(seconds()?),
            EXPIRES_AFTER => lasts = seconds()?,
            // The highest bit: whoever does not know this must not trust the signature.
            other if kind & 0x80 != 0 && !KNOWN.contains(&other) => return None,
            _ => {}
        }
        facts = rest;
    }
    let made = made?;
    (lasts == 0 || made.saturating_add(lasts) > now).then_some(made)
}
