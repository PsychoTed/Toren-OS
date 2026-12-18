// SPDX-License-Identifier: MIT OR Apache-2.0
//! Text for the user: names, sizes and times.

/// A name from the pool, printable: TFS names are bytes, so anything that is not printable
/// UTF-8 (control characters, invalid sequences) is shown escaped as `\xNN`.
pub fn name(b: &[u8]) -> String {
    let mut out = String::new();
    for chunk in b.utf8_chunks() {
        for c in chunk.valid().chars() {
            if c.is_control() || c == '\\' {
                for byte in c.to_string().bytes() {
                    out.push_str(&format!("\\x{byte:02x}"));
                }
            } else {
                out.push(c);
            }
        }
        for byte in chunk.invalid() {
            out.push_str(&format!("\\x{byte:02x}"));
        }
    }
    out
}

/// A size in bytes, shortened (`1.5 MiB`).
pub fn size(n: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// A TFS time (ns since 1970, UTC) as `YYYY-MM-DD HH:MM`.
pub fn time(ns: u64) -> String {
    let secs = ns / 1_000_000_000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date (H. Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_escape_control_and_invalid_bytes() {
        assert_eq!(name(b"plain.txt"), "plain.txt");
        assert_eq!(name("åäö".as_bytes()), "åäö");
        assert_eq!(name(b"a\nb"), "a\\x0ab");
        assert_eq!(name(b"a\xffb"), "a\\xffb");
        assert_eq!(name(b"a\\b"), "a\\x5cb");
    }

    #[test]
    fn times_and_sizes() {
        assert_eq!(time(0), "1970-01-01 00:00");
        // 2026-12-18 12:34:56 UTC
        assert_eq!(time(1_797_597_296_000_000_000), "2026-12-18 12:34");
        assert_eq!(time(951_782_400_000_000_000), "2000-02-29 00:00");
        assert_eq!(size(512), "512 B");
        assert_eq!(size(1536), "1.5 KiB");
    }
}
