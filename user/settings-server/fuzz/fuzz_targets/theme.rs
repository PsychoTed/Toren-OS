// SPDX-License-Identifier: MIT OR Apache-2.0
#![no_main]
#![forbid(unsafe_code)]

#[allow(dead_code)]
#[path = "../../src/document.rs"]
mod document;
#[path = "../../src/theme.rs"]
mod theme;

use libfuzzer_sys::fuzz_target;
use toren_settings::{ThemeId, ThemeResult};

fuzz_target!(|data: &[u8]| {
    let id = ThemeId::new("sample").unwrap();
    let (report, values) = theme::check(id, data);
    assert_eq!(report.result == ThemeResult::Ok, values.is_some());
    if let Some(values) = values {
        let mut bytes = [0; 2048];
        let n = theme::export(id, &values, &mut bytes).unwrap();
        assert_eq!(theme::check(id, &bytes[..n]).1, Some(values));
    }
});
