// SPDX-License-Identifier: MIT OR Apache-2.0
//! The calls to `sound-service` (docs/SOUND.md): protocol 16 for programs that play and for the volume, through the
//! capability `sound`, and protocol 17 for what has a sound controller, through `sound-link`. The sound itself goes
//! through shared memory (`sound-ring.rs`).
//!
//! Every reply has the op [`OK`], or [`FAILURE`] with a `u32` code.

pub const PROTOCOL: u16 = 16;
pub const VERSION: u16 = 1;

/// Empty, with the program's object (READ | MAP) and its notification (SEND). Reply: empty, with the service's. The
/// program writes the sound. The stream ends when it says [`super::sound_ring::ENDED`] or when the program is gone.
pub const PLAY: u32 = 1;
/// Empty. Reply: a [`Volume`], and `u8` 1 if there is something to play on.
pub const VOLUME: u32 = 2;
/// A [`Volume`]. Reply: empty.
pub const SET_VOLUME: u32 = 3;
/// Empty. Reply: the `u64` badge that [`SILENCE`] knows the program by, with a capability (SEND | GRANT) that may only play, for a program that the caller starts. Its streams
/// count apart from others'. Only for who may do everything.
pub const PLAYER: u32 = 4;
/// The `u64` badge of a [`PLAYER`], or of an app that the kernel started, and `u8` 1 if nothing that it plays is heard from now on, 0 if it is heard again. A silent program
/// notices nothing: its sound is taken in time and thrown away, so that a film goes on. Whoever asked for silence takes it back
/// when the program has ended: there is only room for so many. Reply: empty. Only for who may do everything.
pub const SILENCE: u32 = 5;

pub const LINK_PROTOCOL: u16 = 17;
pub const LINK_VERSION: u16 = 1;
/// `u32`: how many frames the controller takes at a time ([`PERIOD_MIN`] to [`PERIOD_MAX`]). Capabilities and reply as
/// [`PLAY`], but here the service writes the sound. A second one through a capability with the same badge replaces the
/// first (a driver that was started again).
pub const ATTACH: u32 = 1;
pub const PERIOD_MIN: u32 = 64;
pub const PERIOD_MAX: u32 = 2048;

pub const OK: u32 = 0;
pub const FAILURE: u32 = 0xffff_ffff;
pub const ERR_MALFORMED: u32 = 1;
/// No room for another stream, or another controller is attached.
pub const ERR_BUSY: u32 = 2;
pub const ERR_NO_MEMORY: u32 = 3;
/// The capability is for something else.
pub const ERR_RIGHT: u32 = 4;

/// What a badge says that its holder may do. 0 may do everything.
pub mod rights {
    pub const PLAY: u64 = 1;
    pub const SET_VOLUME: u64 = 2;
    /// In the badge of a [`PLAYER`](super::PLAYER), over its number. The kernel's numbers for apps do not have it.
    pub const PLAYER: u64 = 1 << 63;

    /// The badge of one program, by its number, and not of the system.
    pub fn is_program(badge: u64) -> bool {
        (badge & !PLAYER) >> 8 != 0
    }

    pub fn allows(badge: u64, right: u64) -> bool {
        badge == 0 || badge & right != 0
    }
}

/// How loud everything is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Volume {
    /// 0 to 100.
    pub percent: u8,
    pub muted: bool,
}

impl Volume {
    /// Before anybody has chosen one. Not full: nobody knows how loud the loudspeakers are.
    pub const FIRST: Self = Self {
        percent: 60,
        muted: false,
    };

    pub fn encode(self) -> [u8; 2] {
        [self.percent, self.muted.into()]
    }

    pub fn decode(bytes: [u8; 2]) -> Option<Self> {
        match bytes {
            [percent @ 0..=100, muted @ 0..=1] => Some(Self {
                percent,
                muted: muted == 1,
            }),
            _ => None,
        }
    }
}
