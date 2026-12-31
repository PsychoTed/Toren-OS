// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every check of an update file, free of system calls so that the host tests run them.

use crate::built;
use crate::image::{BLOCK, Image};
use alloc::vec::Vec;
use tfs::format::{FORMAT_MAJOR, FORMAT_MINOR, KNOWN_INCOMPAT, KNOWN_RO_COMPAT};
use toren_update::{
    Files, HEAD, Manifest, PublicKey, Refused, SECURITY_VERSION, System, Version, commit,
};

/// The version of Toren OS that this program is part of.
pub fn running() -> System {
    let number = |text: Option<&str>| text.and_then(|t| t.parse().ok()).unwrap_or(0);
    System {
        version: Version::parse(built::VERSION).expect("the version in kernel/Cargo.toml"),
        security: SECURITY_VERSION,
        made: number(option_env!("TOREN_COMMIT_TIME")),
        commit: option_env!("TOREN_COMMIT")
            .and_then(commit)
            .unwrap_or_default(),
        files: Files {
            major: FORMAT_MAJOR,
            minor: FORMAT_MINOR,
            ro_compat: KNOWN_RO_COMPAT,
            incompat: KNOWN_INCOMPAT,
        },
    }
}

/// An update file that may be installed.
#[derive(Debug)]
pub struct Update<'a> {
    pub manifest: Manifest,
    /// The signed part, which is kept beside the system.
    pub head: &'a [u8],
    pub image: Image<'a>,
}

/// Check the file in `memory`, which is whole pages with zeros after the file's end.
pub fn check<'a>(memory: &'a [u8], running: &System) -> Result<Update<'a>, &'static str> {
    let keys: Vec<_> = built::KEYS
        .iter()
        .filter_map(|file| PublicKey::parse(file))
        .collect();
    check_with(memory, running, &keys)
}

fn check_with<'a>(
    memory: &'a [u8],
    running: &System,
    keys: &[PublicKey<'_>],
) -> Result<Update<'a>, &'static str> {
    let manifest = toren_update::open(memory, keys).map_err(Refused::text)?;
    let (head, rest) = memory.split_at(HEAD);
    let damaged = Refused::Damaged.text();
    let bytes = usize::try_from(manifest.image_bytes).map_err(|_| damaged)?;
    let (image, after) = rest.split_at_checked(bytes).ok_or(damaged)?;
    if after.len() >= BLOCK || after.iter().any(|&b| b != 0) {
        return Err(damaged);
    }
    manifest.check_image(image).map_err(Refused::text)?;
    manifest.may_follow(running).map_err(Refused::text)?;
    let image = Image::parse(image)?;
    // Without a first block it could never be made startable.
    image.block(0).ok_or("the system image is not complete")?;
    Ok(Update {
        manifest,
        head,
        image,
    })
}

/// One letter of the code that the person types: no 0 and O, or 1 and I.
pub fn code_letter(random: u8) -> u8 {
    b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789"[usize::from(random % 32)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha384};
    use std::vec;
    use toren_update::SecretKey;

    /// An image of 4 blocks with data in the first two.
    fn image() -> Vec<u8> {
        let mut image = crate::image::MAGIC.to_vec();
        image.extend(4u64.to_le_bytes());
        for number in [0u32, 1, 0, 2] {
            image.extend(number.to_le_bytes());
        }
        image.extend(vec![7; 2 * BLOCK]);
        image
    }

    fn file(key: &SecretKey, image: &[u8], change: impl Fn(&mut Manifest)) -> Vec<u8> {
        let mut manifest = Manifest {
            system: running(),
            image_bytes: image.len() as u64,
            image_sha384: Sha384::digest(image).into(),
            slot_blocks: 260,
        };
        change(&mut manifest);
        let mut file = key.sign(&manifest);
        file.extend(image);
        file.resize(file.len().next_multiple_of(BLOCK), 0);
        file
    }

    #[test]
    fn a_right_file_is_accepted_and_others_are_not() {
        let key = SecretKey::from_secret(&[1; 32]);
        let public = key.public();
        let keys = [PublicKey::parse(&public).unwrap()];
        let image = image();
        let good = file(&key, &image, |_| ());
        let update = check_with(&good, &running(), &keys).unwrap();
        assert_eq!((update.head.len(), update.image.blocks), (HEAD, 4));

        // The keys of this version: a test key is not one of them.
        assert!(check(&good, &running()).is_err());
        let refused = |file: &[u8]| check_with(file, &running(), &keys).unwrap_err();
        // More after the file, less of it, and a changed image.
        for bytes in [
            [&good[..], &[0; BLOCK]].concat(),
            good[..good.len() - BLOCK].to_vec(),
            good.iter()
                .enumerate()
                .map(|(i, b)| b ^ u8::from(i == HEAD + 5000))
                .collect(),
            good.iter()
                .enumerate()
                .map(|(i, b)| b ^ u8::from(i == good.len() - 1))
                .collect(),
        ] {
            assert_eq!(refused(&bytes), Refused::Damaged.text());
        }
        // Signed, but not what may be installed.
        let old = file(&key, &image, |m| m.system.version = Version([0, 0, 1]));
        assert_eq!(refused(&old), Refused::Older.text());
        let empty = file(&key, b"nothing", |_| ());
        assert!(refused(&empty).contains("no system image"));
    }

    #[test]
    fn every_key_file_can_be_read() {
        assert!(!built::KEYS.is_empty(), "no update file could be installed");
        assert!(
            built::KEYS
                .iter()
                .all(|file| PublicKey::parse(file).is_some())
        );
    }
}
