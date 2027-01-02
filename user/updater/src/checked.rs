// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every check of an update file, free of system calls so that the host tests run them.

use crate::image::{BLOCK, Image};
use crate::this;
use toren_update::{HEAD, Manifest, PublicKey, Refused, System};

/// An update file that may be installed.
#[derive(Debug)]
pub struct Update<'a> {
    pub manifest: Manifest,
    /// The signed part, which is kept beside the system.
    pub head: &'a [u8],
    pub image: Image<'a>,
}

/// Check the file in `memory`, which is whole pages with zeros after the file's end. No security version below `lowest`
/// is accepted.
pub fn check<'a>(
    memory: &'a [u8],
    running: &System,
    lowest: u32,
) -> Result<Update<'a>, &'static str> {
    check_with(memory, running, lowest, &this::keys())
}

fn check_with<'a>(
    memory: &'a [u8],
    running: &System,
    lowest: u32,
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
    // This one may be the previous version, to which the user went back.
    if manifest.system.security < lowest {
        return Err(Refused::Security.text());
    }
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
    use crate::built;
    use crate::this::running;
    use alloc::vec::Vec;
    use sha2::{Digest, Sha384};
    use std::vec;
    use toren_update::{SecretKey, Version};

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
        let update = check_with(&good, &running(), 0, &keys).unwrap();
        assert_eq!((update.head.len(), update.image.blocks), (HEAD, 4));

        // The keys of this version: a test key is not one of them.
        assert!(check(&good, &running(), 0).is_err());
        let refused = |file: &[u8]| check_with(file, &running(), 0, &keys).unwrap_err();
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
        // Of the same security version as the running one, but a later one has worked here.
        let lowest = |number| check_with(&good, &running(), number, &keys).map(|_| ());
        let security = running().security;
        assert_eq!(lowest(security), Ok(()));
        assert_eq!(lowest(security + 1), Err(Refused::Security.text()));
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
        assert!(
            built::NOTICE_KEYS
                .iter()
                .all(|file| toren_update::notice::NoticeKey::parse(file).is_some())
        );
    }
}
