// SPDX-License-Identifier: MIT OR Apache-2.0
//! Each app's private data folder (GUI-115, ADR-0038 section 5): where it
//! is, and the rule that no pick ever reaches it.

use alloc::vec::Vec;

/// The one home there is until there are user accounts (ADR-0038).
pub(crate) const HOME: &[u8] = b"/user";

/// Where each app's private folders live today (ADR-0038 section 5 puts
/// them in `/home/<user>/apps/<id>/` once homes exist; `/user` is the one
/// home now). The file dialog never shows or grants anything below it.
pub(crate) const APP_DATA: &[u8] = b"/user/apps";

/// The data folder of the app with this manifest id; `None` for an id
/// that is not a plain manifest id (`a-z`, `0-9`, `-`), which could
/// otherwise name another place.
pub(crate) fn app_data_path(id: &str) -> Option<Vec<u8>> {
    let plain = !id.is_empty()
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    plain.then(|| [APP_DATA, b"/", id.as_bytes(), b"/data"].concat())
}

/// `path` is the apps' folder, inside it, or a folder that contains it.
pub(crate) fn inside_app_data(path: &[u8]) -> bool {
    let under = |outer: &[u8], inner: &[u8]| {
        inner.starts_with(outer) && matches!(inner.get(outer.len()), None | Some(b'/'))
    };
    under(APP_DATA, path) || under(path, APP_DATA) || path == b"/"
}
