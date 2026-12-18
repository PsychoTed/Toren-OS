// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;
use alloc::vec;

const EN: &str = "\
# The calculator's texts.
title = Calculator
clear = Clear
greeting = Hello, { $name }!
long =
    First line,
    second line.
windows = { $count ->
    [0] No windows
    [one] One window open
   *[other] { $count } windows open
}
only-en = English only
";

const SV: &str = "\
title = Kalkylator
clear = Rensa
greeting = Hej { $name }!
long = Rad ett,
    rad två.
windows = { $count ->
    [one] Ett fönster öppet
   *[other] { $count } fönster öppna
}
";

fn text(bundle: &Bundle, id: &str, args: &[(&str, Value<'_>)]) -> String {
    let mut out = String::new();
    assert!(bundle.format(id, args, &mut out), "{id}");
    out
}

#[test]
fn plain_variables_and_multiline_values() {
    let en = Bundle::parse("en", EN).unwrap();
    assert_eq!(text(&en, "title", &[]), "Calculator");
    assert_eq!(
        text(&en, "greeting", &[("name", Value::Str("John"))]),
        "Hello, John!"
    );
    assert_eq!(text(&en, "greeting", &[]), "Hello, {$name}!");
    assert_eq!(text(&en, "long", &[]), "First line,\nsecond line.");
    let sv = Bundle::parse("sv", SV).unwrap();
    assert_eq!(text(&sv, "long", &[]), "Rad ett,\nrad två.");
    assert!(!sv.format("nope", &[], &mut String::new()));
}

#[test]
fn selections_use_exact_numbers_then_plural_categories() {
    let en = Bundle::parse("en", EN).unwrap();
    let windows = |n| text(&en, "windows", &[("count", Value::Int(n))]);
    assert_eq!(windows(0), "No windows");
    assert_eq!(windows(1), "One window open");
    assert_eq!(windows(5), "5 windows open");
    // No argument: the default variant.
    assert_eq!(text(&en, "windows", &[]), "{$count} windows open");
    let sv = Bundle::parse("sv", SV).unwrap();
    assert_eq!(
        text(&sv, "windows", &[("count", Value::Int(0))]),
        "0 fönster öppna"
    );
}

#[test]
fn the_user_language_falls_back_to_english() {
    let files = [("en", EN), ("sv", SV)];
    let sv = Localizer::select("sv-SE", &files).unwrap();
    assert_eq!(sv.language(), "sv");
    assert_eq!(sv.text(MsgId("clear")), "Rensa");
    assert_eq!(sv.text(MsgId("only-en")), "English only");
    assert_eq!(sv.text(MsgId("missing-everywhere")), "missing-everywhere");
    let de = Localizer::select("de", &files).unwrap();
    assert_eq!(de.language(), "en");
    assert_eq!(de.text(MsgId("clear")), "Clear");
    let en = Bundle::parse("en", EN).unwrap();
    let sv = Bundle::parse("sv", SV).unwrap();
    assert_eq!(missing(&en, &sv), vec!["only-en"]);
}

#[test]
fn outside_the_subset_is_an_error_with_its_line() {
    let kind = |source: &str| Bundle::parse("en", source).map(|_| ()).unwrap_err();
    let at = |line, kind| ParseError { line, kind };
    assert_eq!(
        kind("a = x\n-brand = Toren\n"),
        at(2, ErrorKind::Unsupported)
    );
    assert_eq!(
        kind("a = x\n    .title = y\n"),
        at(2, ErrorKind::Unsupported)
    );
    assert_eq!(kind("a = { NUMBER($n) }\n"), at(1, ErrorKind::Unsupported));
    assert_eq!(kind("a = { \"literal\" }\n"), at(1, ErrorKind::Unsupported));
    assert_eq!(kind("a = { $n\n"), at(1, ErrorKind::Brace));
    assert_eq!(kind("a = x }\n"), at(1, ErrorKind::Brace));
    assert_eq!(kind("a = x\na = y\n"), at(2, ErrorKind::Duplicate));
    assert_eq!(kind("1a = x\n"), at(1, ErrorKind::Entry));
    assert_eq!(kind("  a = x\n"), at(1, ErrorKind::Entry));
    assert_eq!(kind("a =\n"), at(1, ErrorKind::Entry));
    assert_eq!(
        kind("a = { $n ->\n  [one] x\n  [other] y\n}\n"),
        at(1, ErrorKind::Default)
    );
    assert_eq!(
        kind("a = { $n ->\n *[one] x\n *[other] y\n}\n"),
        at(3, ErrorKind::Default)
    );
    assert_eq!(
        kind("a = { $n ->\n *[one] { $m ->\n *[x] y\n }\n}\n"),
        at(2, ErrorKind::Unsupported)
    );
}

#[test]
fn plural_rules_and_number_formats() {
    assert_eq!(plural_category("sv", 1), Plural::One);
    assert_eq!(plural_category("sv", 0), Plural::Other);
    assert_eq!(plural_category("fr", 0), Plural::One);
    assert_eq!(plural_category("fr", 2_000_000), Plural::Many);
    assert_eq!(plural_category("ru", 21), Plural::One);
    assert_eq!(plural_category("ru", 22), Plural::Few);
    assert_eq!(plural_category("ru", 12), Plural::Many);
    assert_eq!(plural_category("pl", 1), Plural::One);
    assert_eq!(plural_category("pl", 21), Plural::Many);
    assert_eq!(plural_category("xx", 1), Plural::Other);
    assert_eq!(localize_decimal("sv", "-0.3"), "-0,3");
    assert_eq!(localize_decimal("en-GB", "0.3"), "0.3");
}

#[test]
fn generated_ids_are_constants_for_every_message() {
    let rs = ids_rs("clear-all = Clear\ntitle = T\n").unwrap();
    assert!(
        rs.contains("pub const CLEAR_ALL: toren_i18n::MsgId = toren_i18n::MsgId(\"clear-all\");")
    );
    assert!(rs.contains("pub const TITLE:"));
}
