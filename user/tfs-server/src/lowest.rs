// SPDX-License-Identifier: MIT OR Apache-2.0
//! The lowest security version that may be installed on this computer (ADR-0058): the highest one that has worked here.
//!
//! The previous version of Toren stays on the disk. If the user goes back to it, it must not take in a version with a
//! hole that a later one closed. `updater` asks for the number, and nobody can change it but this server, when the
//! kernel says that the running version works.
//!
//! The file is beside a key, because no version of this server lets anybody reach that directory.

use super::{Code, Service, split};
use crate::access::{KEYS_ROOT, LOWEST_SECURITY};
use crate::protocol::{ERR_INTERNAL, ERR_NOT_FOUND, ERR_NOT_KEPT, STATE_RAM};
use tfs::dev::BlockDevice;

impl<D: BlockDevice> Service<D> {
    /// `LOWEST_SECURITY`: the number on the disk. 0: none yet. An error if it is not known: then nothing may be installed.
    pub(super) fn lowest(&mut self) -> Result<u32, Code> {
        if self.state() == STATE_RAM {
            return Err(ERR_NOT_KEPT);
        }
        let Some(file) = self.whole(LOWEST_SECURITY)? else {
            return Ok(0);
        };
        let number = <[u8; 4]>::try_from(&file[..]).map_err(|_| ERR_INTERNAL)?;
        Ok(u32::from_le_bytes(number))
    }

    /// The running version, with this security version, works: from now on nothing lower.
    #[allow(dead_code)] // the installer, which shares this file, serves nobody
    pub fn system_works(&mut self, number: u32) {
        let kept = match self.lowest() {
            Err(ERR_NOT_KEPT) => return,
            Ok(kept) if kept >= number => return,
            Ok(_) => self.write_lowest(number),
            Err(code) => Err(code),
        };
        match kept {
            Ok(()) => self.log(format_args!(
                "the lowest security version for updates is now {number}"
            )),
            Err(code) => self.log(format_args!(
                "WARNING the lowest security version for updates could not be kept (error {code})"
            )),
        }
    }

    fn write_lowest(&mut self, number: u32) -> Result<(), Code> {
        let (above, _) = split(KEYS_ROOT)?;
        for path in [above, KEYS_ROOT] {
            if self.look(path) == Err(ERR_NOT_FOUND) {
                self.mutate(path, |fs, vol, dir, name| {
                    fs.mkdir(vol, dir, name).map(drop)
                })?;
            }
        }
        self.write(LOWEST_SECURITY, 0, &number.to_le_bytes())
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::Access;
    use crate::protocol;

    fn ask(s: &mut Service, access: Access) -> Result<u32, Code> {
        let mut out = [0; 8];
        let (op, len) = s.handle(access, protocol::LOWEST_SECURITY, b"", &mut out, 1);
        assert_eq!(len, 4);
        let number = u32::from_le_bytes(*out.first_chunk().unwrap());
        match op {
            protocol::LOWEST_SECURITY => Ok(number),
            _ => Err(number),
        }
    }

    #[test]
    fn the_highest_that_worked_stays_and_only_the_updater_is_told() {
        let mut s = Service::new(1024, [7; 32], 1).unwrap();
        // Files in memory are gone at the next start.
        s.system_works(3);
        assert_eq!(ask(&mut s, Access::Updates), Err(ERR_NOT_KEPT));

        s.set_on_disk();
        assert_eq!(ask(&mut s, Access::Updates), Ok(0));
        // After the last one the user went back to the first.
        for (worked, lowest) in [(3, 3), (3, 3), (9, 9), (3, 9)] {
            s.system_works(worked);
            assert_eq!(ask(&mut s, Access::Updates), Ok(lowest));
        }
        use Access::*;
        for access in [General, Settings, Powerbox, Secrets, Apps, Packages] {
            assert!(ask(&mut s, access).is_err());
        }
        // Damaged is not the same as none, and a lower number does not replace it.
        s.write(LOWEST_SECURITY, 4, b"more").unwrap();
        s.system_works(3);
        assert_eq!(ask(&mut s, Access::Updates), Err(ERR_INTERNAL));
    }
}
