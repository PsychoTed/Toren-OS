// SPDX-License-Identifier: MIT OR Apache-2.0
//! A look, a scale or a resolution on trial (ADR-0043): shown at once, saved only when someone
//! with the general endpoint says so. The settings service holds the timer.
use super::{BUFFER, Client, ClientError, Key, Request, Theme, Value, header, packet};
use libtoren::{Deadline, Error, Message};

/// How long a trial is shown before what was saved returns.
pub const TRIAL_NS: u64 = 15_000_000_000;

/// What a trial changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Tried {
    /// The theme and the style.
    Look = 0,
    /// `display.scale`.
    Scale = 1,
    /// `display.resolution`.
    Resolution = 2,
}

impl Tried {
    /// The trial that covers `key`, if one can.
    pub fn of(key: Key) -> Option<Self> {
        match key {
            Key::DisplayScale => Some(Self::Scale),
            Key::DisplayResolution => Some(Self::Resolution),
            key => key.is_theme().then_some(Self::Look),
        }
    }

    pub fn covers(self, key: Key) -> bool {
        Self::of(key) == Some(self)
    }
}

/// The running trial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Running {
    /// When it ends (monotonic ns).
    pub until: u64,
    pub tried: Tried,
}

/// The answer to `Request::Trial`: the time when the running trial ends and what
/// it changes, or nothing without one.
pub fn write_trial(trial: Option<Running>, buf: &mut [u8; BUFFER]) -> Result<usize, Error> {
    let Some(Running { until, tried }) = trial else {
        return header(buf, 17, 0);
    };
    buf[16..24].copy_from_slice(&until.to_le_bytes());
    buf[24] = tried as u8;
    header(buf, 17, 9)
}

fn decode_trial(bytes: &[u8]) -> Result<Option<Running>, Error> {
    let packet = packet(bytes)?;
    if packet.op != 17 {
        return Err(Error::InvalidArgument);
    }
    if packet.payload.is_empty() {
        return Ok(None);
    }
    let (until, tried) = packet
        .payload
        .split_first_chunk()
        .ok_or(Error::InvalidArgument)?;
    let tried = match tried {
        [0] => Tried::Look,
        [1] => Tried::Scale,
        [2] => Tried::Resolution,
        _ => return Err(Error::InvalidArgument),
    };
    let until = u64::from_le_bytes(*until);
    Ok(Some(Running { until, tried }))
}

impl Client {
    /// Show a bundled theme for [`TRIAL_NS`]. `ThemeOp::Try` does the same
    /// with a saved one.
    pub fn try_theme(self, theme: Theme, deadline: Deadline) -> Result<u64, ClientError> {
        Ok(self
            .call(Request::TryTheme(theme), None, deadline)?
            .revision)
    }

    /// Show the desktop at this scale or resolution for [`TRIAL_NS`].
    pub fn try_display(self, value: Value, deadline: Deadline) -> Result<u64, ClientError> {
        Ok(self
            .call(Request::TryDisplay(value), None, deadline)?
            .revision)
    }

    /// Save what is on trial, or drop it. `Status::Expired` when the trial
    /// had ended by itself.
    pub fn end_trial(self, keep: bool, deadline: Deadline) -> Result<u64, ClientError> {
        Ok(self
            .call(Request::EndTrial { keep }, None, deadline)?
            .revision)
    }

    /// The running trial.
    pub fn trial(self, deadline: Deadline) -> Result<Option<Running>, ClientError> {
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
    use crate::{Authority, Resolution, Scale, ThemeId, ThemeOp};

    #[test]
    fn an_importer_may_start_a_trial_but_never_keep_one() {
        let id = ThemeId::new("mine").unwrap();
        let half = Resolution::percent(50).unwrap();
        for (request, import) in [
            (Request::TryTheme(Theme::Day), true),
            (Request::TryDisplay(Value::Scale(Scale::AUTO)), true),
            (Request::TryDisplay(Value::Resolution(half)), true),
            (Request::Set(Value::Scale(Scale::AUTO)), false),
            (Request::Set(Value::Resolution(half)), false),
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
            (18, &[]),
            (18, &[10, 0, 0, 0, 125, 0, 0]),
            (18, &[10, 0, 0, 0, 126, 0, 0, 0]),
            (18, &[44, 0, 0, 0, 0, 0, 0, 0]),
            // Only the screen: not the lock on the layout.
            (18, &[2, 0, 0, 0, 1, 0, 0, 0]),
            (18, &[1, 0, 0, 0, 1, 0, 0, 0]),
        ] {
            let mut buf = [0; BUFFER];
            buf[16..16 + payload.len()].copy_from_slice(payload);
            let len = header(&mut buf, op, payload.len()).unwrap();
            assert!(Request::decode(&buf[..len]).is_err(), "{op} {payload:?}");
        }
        let running = |tried| Some(Running { until: 5, tried });
        for trial in [
            None,
            running(Tried::Look),
            running(Tried::Scale),
            running(Tried::Resolution),
        ] {
            let mut buf = [0; BUFFER];
            let len = write_trial(trial, &mut buf).unwrap();
            assert_eq!(decode_trial(&buf[..len]), Ok(trial));
            assert!(decode_trial(&buf[..len - 1]).is_err());
        }
        let mut buf = [0; BUFFER];
        let len = write_trial(running(Tried::Look), &mut buf).unwrap();
        buf[24] = 3;
        assert!(decode_trial(&buf[..len]).is_err());
    }
}
