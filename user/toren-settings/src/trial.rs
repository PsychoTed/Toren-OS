// SPDX-License-Identifier: MIT OR Apache-2.0
//! A look on trial (ADR-0043): shown at once, saved only when someone with the
//! general endpoint says so. The settings service holds the timer.
use super::{BUFFER, Client, ClientError, Request, Theme, header, packet};
use libtoren::{Deadline, Error, Message};

/// How long a look is shown before the saved one returns.
pub const TRIAL_NS: u64 = 15_000_000_000;

/// The answer to `Request::Trial`: when the running trial ends (monotonic
/// ns), 0 without one.
pub fn write_trial(until: u64, buf: &mut [u8; BUFFER]) -> Result<usize, Error> {
    buf[16..24].copy_from_slice(&until.to_le_bytes());
    header(buf, 17, 8)
}

fn decode_trial(bytes: &[u8]) -> Result<Option<u64>, Error> {
    let packet = packet(bytes)?;
    let until = packet
        .payload
        .try_into()
        .map(u64::from_le_bytes)
        .map_err(|_| Error::InvalidArgument)?;
    (packet.op == 17)
        .then_some((until != 0).then_some(until))
        .ok_or(Error::InvalidArgument)
}

impl Client {
    /// Show a bundled theme for [`TRIAL_NS`]. `ThemeOp::Try` does the same
    /// with a saved one.
    pub fn try_theme(self, theme: Theme, deadline: Deadline) -> Result<u64, ClientError> {
        Ok(self
            .call(Request::TryTheme(theme), None, deadline)?
            .revision)
    }

    /// Save the look on trial, or drop it. `Status::Expired` when the trial
    /// had ended by itself.
    pub fn end_trial(self, keep: bool, deadline: Deadline) -> Result<u64, ClientError> {
        Ok(self
            .call(Request::EndTrial { keep }, None, deadline)?
            .revision)
    }

    /// When the running trial ends.
    pub fn trial(self, deadline: Deadline) -> Result<Option<u64>, ClientError> {
        let mut bytes = [0; BUFFER];
        let len = Request::Trial.write(&mut bytes)?;
        let mut message = Message::new(&mut bytes)?;
        message.set_len(len)?;
        self.0.call(&mut message, deadline)?;
        if message.caps().next().is_some() {
            for handle in message.caps() {
                let _ = handle.close();
            }
            return Err(Error::InvalidArgument.into());
        }
        Ok(decode_trial(message.bytes())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Authority, ThemeId, ThemeOp};

    #[test]
    fn an_importer_may_start_a_trial_but_never_keep_one() {
        let id = ThemeId::new("mine").unwrap();
        for (request, import) in [
            (Request::TryTheme(Theme::Day), true),
            (Request::ThemeFile(ThemeOp::Try, id), true),
            (Request::ThemeList(0), true),
            (Request::ThemeFile(ThemeOp::Apply, id), false),
            (Request::EndTrial { keep: true }, false),
            (Request::EndTrial { keep: false }, false),
            (Request::Trial, false),
        ] {
            let mut buf = [0; BUFFER];
            let len = request.write(&mut buf).unwrap();
            assert_eq!(Request::decode(&buf[..len]), Ok(request));
            assert!(request.authorize(Authority::General).is_ok());
            assert_eq!(request.authorize(Authority::Import).is_ok(), import);
            assert!(request.authorize(Authority::Read).is_err());
            assert!(request.authorize(Authority::Desktop).is_err());
        }
    }

    #[test]
    fn only_known_trial_messages_decode() {
        for (op, payload) in [
            (14, [9].as_slice()),
            (14, &[]),
            (15, &[2]),
            (15, &[]),
            (16, &[0]),
        ] {
            let mut buf = [0; BUFFER];
            buf[16..16 + payload.len()].copy_from_slice(payload);
            let len = header(&mut buf, op, payload.len()).unwrap();
            assert!(Request::decode(&buf[..len]).is_err(), "{op} {payload:?}");
        }
        for until in [0, 5] {
            let mut buf = [0; BUFFER];
            let len = write_trial(until, &mut buf).unwrap();
            assert_eq!(decode_trial(&buf[..len]), Ok((until != 0).then_some(until)));
            assert!(decode_trial(&buf[..len - 1]).is_err());
        }
    }
}
