// SPDX-License-Identifier: MIT OR Apache-2.0
//! The files in [`SECRETS_ROOT`](access::SECRETS_ROOT) on a disk that is not encrypted (ADR-0048): AES-256-GCM-SIV, the
//! cipher of TFS's own blocks, with a random nonce for every write and a key that this Toren made.
//!
//! **The key is on the same disk.** Whoever has the disk and knows where to look can read the files. What this does is
//! that a password does not stand there as text, for whoever searches the disk or looks at a copy of a part of it.
//! Later the computer's TPM can hold the key: then only [`Service::file_key`] changes.
//!
//! `vm-host` knows nothing of this. It reads and writes the file as it is on an encrypted disk.

use super::{Code, Service, split};
use crate::access::{KEYS_ROOT, SECRETS_KEY};
use crate::protocol::{ERR_DENIED, ERR_INTERNAL, ERR_NOT_FOUND, ERR_TOO_LARGE};
use aes_gcm_siv::aead::{AeadInOut, KeyInit};
use aes_gcm_siv::{Aes256GcmSiv, Nonce, Tag};
use alloc::vec::Vec;
use tfs::dev::BlockDevice;
use zeroize::Zeroizing;

/// The mark (also what the cipher binds the text to), the nonce, the tag, the text.
const MARK: &[u8; 8] = b"TOSEAL1\n";
const NONCE: usize = 12;
const TAG: usize = 16;
const HEAD: usize = MARK.len() + NONCE + TAG;
const KEY: usize = 32;
/// One request writes all of a file, so none is longer than a message.
const LONGEST: usize = HEAD + libtoren::wire::MAX_MESSAGE;

fn seal(key: &[u8; KEY], nonce: [u8; NONCE], text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(HEAD + text.len());
    out.extend_from_slice(MARK);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&[0; TAG]);
    out.extend_from_slice(text);
    let (head, body) = out.split_at_mut(HEAD);
    let tag = Aes256GcmSiv::new(key.into())
        .encrypt_inout_detached(&Nonce::from(nonce), MARK, body.into())
        .ok()?;
    head[HEAD - TAG..].copy_from_slice(&tag);
    Some(out)
}

/// `None`: another key, damaged, or not such a file.
fn open(key: &[u8; KEY], file: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let rest = file.strip_prefix(MARK)?;
    let (nonce, rest) = rest.split_first_chunk::<NONCE>()?;
    let (tag, body) = rest.split_first_chunk::<TAG>()?;
    let mut text = Zeroizing::new(body.to_vec());
    Aes256GcmSiv::new(key.into())
        .decrypt_inout_detached(
            &Nonce::from(*nonce),
            MARK,
            text.as_mut_slice().into(),
            &Tag::from(*tag),
        )
        .ok()?;
    Some(text)
}

impl<D: BlockDevice> Service<D> {
    /// All of a small file. `None`: there is none.
    pub(super) fn whole(&mut self, path: &[u8]) -> Result<Option<Zeroizing<Vec<u8>>>, Code> {
        let obj = match self.look(path) {
            Ok(obj) => obj,
            Err(ERR_NOT_FOUND) => return Ok(None),
            Err(code) => return Err(code),
        };
        let size = usize::try_from(self.info(obj)?.size).map_err(|_| ERR_TOO_LARGE)?;
        if size > LONGEST {
            return Err(ERR_TOO_LARGE);
        }
        let mut all = Zeroizing::new(alloc::vec![0; size]);
        let len = self.read_file(obj, 0, &mut all)?;
        // Nothing of it stays in the server.
        zeroize::Zeroize::zeroize(&mut self.last_read.data);
        all.truncate(len);
        Ok(Some(all))
    }

    /// The key as it is on the disk. `None`: there is none, or it is not one.
    fn file_key(&mut self) -> Result<Option<Zeroizing<[u8; KEY]>>, Code> {
        let Some(file) = self.whole(SECRETS_KEY)? else {
            return Ok(None);
        };
        Ok(<[u8; KEY]>::try_from(&file[..]).ok().map(Zeroizing::new))
    }

    fn new_file_key(&mut self) -> Result<Zeroizing<[u8; KEY]>, Code> {
        let key = Zeroizing::new((self.random)().ok_or(ERR_INTERNAL)?);
        let (above, _) = split(KEYS_ROOT)?;
        for path in [above, KEYS_ROOT] {
            if self.look(path) == Err(ERR_NOT_FOUND) {
                self.mutate(path, |fs, vol, dir, name| {
                    fs.mkdir(vol, dir, name).map(drop)
                })?;
            }
        }
        self.write(SECRETS_KEY, 0, &key[..])?;
        Ok(key)
    }

    /// `WRITE` of a secret on an open disk: the whole file at once.
    pub(super) fn write_under_key(
        &mut self,
        path: &[u8],
        offset: u64,
        text: &[u8],
    ) -> Result<usize, Code> {
        if offset != 0 {
            return Err(ERR_DENIED);
        }
        let key = match self.file_key()? {
            Some(key) => key,
            None => self.new_file_key()?,
        };
        let random = (self.random)().ok_or(ERR_INTERNAL)?;
        let nonce = *random.first_chunk().ok_or(ERR_INTERNAL)?;
        let file = seal(&key, nonce, text).ok_or(ERR_INTERNAL)?;
        self.write(path, 0, &file)
    }

    /// `READ` of a secret on an open disk. One that cannot be opened again is as good as gone: the log says so, and the
    /// next write replaces it.
    pub(super) fn read_under_key(
        &mut self,
        offset: u64,
        path: &[u8],
        out: &mut [u8],
    ) -> Result<usize, Code> {
        let file = self.whole(path)?.ok_or(ERR_NOT_FOUND)?;
        let key = self.file_key()?;
        let Some(text) = key.and_then(|key| open(&key, &file)) else {
            self.log(format_args!(
                "WARNING the saved passwords cannot be opened: the file or its key is damaged"
            ));
            return Err(ERR_NOT_FOUND);
        };
        let rest = usize::try_from(offset).ok().and_then(|at| text.get(at..));
        let rest = rest.unwrap_or_default();
        let (size, room) = out.split_first_chunk_mut::<8>().ok_or(ERR_INTERNAL)?;
        *size = (text.len() as u64).to_le_bytes();
        let len = rest.len().min(room.len());
        room[..len].copy_from_slice(&rest[..len]);
        Ok(8 + len)
    }
}
