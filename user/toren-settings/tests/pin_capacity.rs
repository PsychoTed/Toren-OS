// SPDX-License-Identifier: MIT OR Apache-2.0
#[path = "../src/pin_capacity.rs"]
mod pin_capacity;
#[path = "../pin_dictionary.rs"]
mod pin_dictionary;

#[test]
fn dictionary_capacity_includes_terminal() {
    let mut ids = vec!["terminal".to_owned()];
    ids.extend((1..39).map(|i| format!("app-{i}")));
    pin_dictionary::check(&ids);
    ids.push("app-39".into());
    assert!(std::panic::catch_unwind(|| pin_dictionary::check(&ids)).is_err());
}
