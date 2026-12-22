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
    let mut panel = None;
    let (report, values) = theme::check_with_panel(id, data, &mut panel);
    assert_eq!(report.result == ThemeResult::Ok, values.is_ok());
    // As the isolated reader does it: the file brings its own ID.
    let (mut own, mut own_panel) = (None, None);
    if let Ok(values) = theme::check_document(&mut own, data, &mut own_panel).1 {
        let result = toren_settings::reader::encode_result(own.unwrap(), &values, own_panel);
        assert_eq!(
            toren_settings::reader::validate_result(&result).unwrap().0,
            own.unwrap()
        );
    }
    if let Ok(values) = values {
        let encoded = toren_settings::reader::encode(&values, panel);
        let checked = toren_settings::reader::validate(&encoded).unwrap();
        for value in checked.settings() {
            assert!(value.key().is_theme());
            assert_eq!(values[value.key() as usize], value);
        }
        assert_eq!(checked.panel_height, panel);
        let mut bytes = [0; 2048];
        let n = theme::import(id, &encoded, &mut bytes).unwrap();
        let mut saved_height = None;
        assert_eq!(
            theme::check_with_panel(id, &bytes[..n], &mut saved_height).1,
            Ok(values)
        );
        assert_eq!(saved_height, panel);
        let n = theme::export(id, &values, &mut bytes).unwrap();
        assert_eq!(theme::check(id, &bytes[..n]).1, Some(values));
    }
});
