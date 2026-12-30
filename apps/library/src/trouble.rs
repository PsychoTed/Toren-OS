// SPDX-License-Identifier: MIT OR Apache-2.0
//! Why something failed, from the service's code (`user/packages-exit.rs`).

use crate::{exit, ids};
use toren_gui::app::Text;

/// `toren_net`'s codes for a server that could not prove who it is, and for an answer that makes no sense.
const DISTRUSTED: core::ops::RangeInclusive<u32> = 200..=204;
const ANSWER: u32 = 208;
/// The network's code without a network.
const OFFLINE: u32 = 2;
/// The file service's code when somebody else has the folder.
const BUSY: u32 = 22;
/// Its code when the room ran out.
const FULL: u32 = 7;

pub fn explain(code: u32) -> Text {
    let detail = code & exit::DETAIL;
    Text::id(match code & !exit::DETAIL {
        exit::SERVER if detail == OFFLINE => ids::OFFLINE,
        exit::SERVER if detail == ANSWER => ids::STRANGE_ANSWER,
        exit::SERVER if DISTRUSTED.contains(&detail) => ids::DISTRUSTED,
        exit::SERVER => ids::NO_ANSWER,
        exit::DISK if detail == BUSY => ids::TERMINAL_BUSY,
        exit::DISK if detail == FULL => ids::DISK_FULL,
        exit::REPOSITORY => ids::WRONG_SIGNATURE,
        exit::OLD => ids::OLD_LIST,
        exit::UNKNOWN => ids::NOT_THERE,
        exit::NOT_INSTALLED => ids::IS_NOT_INSTALLED,
        exit::INCOMPLETE => ids::CANNOT_INSTALL,
        exit::NO_MEMORY => ids::NO_MEMORY,
        exit::NO_SPACE => return Text::id(ids::NO_SPACE).with("mb", i64::from(detail)),
        _ => return Text::id(ids::DISK_TROUBLE).with("code", i64::from(detail)),
    })
}
