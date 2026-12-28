// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the guest's program says about its real network card (tools/driver-vm/init): `driver-vm: link MAC wired` or
//! `wifi`, `driver-vm: carrier 0` or `1`, `driver-vm: card gone`.

/// The real card, while there is one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Uplink {
    /// Its address, which Toren uses as its own.
    pub address: Option<[u8; 6]>,
    pub carrier: bool,
    wired: bool,
}

impl Uplink {
    /// A wired card with a cable.
    pub fn cable(&self) -> bool {
        self.wired && self.carrier
    }

    /// Takes a line that Linux printed. Answers `true` if it changed something.
    pub fn line(&mut self, line: &str) -> bool {
        let before = *self;
        let Some(news) = line.strip_prefix("driver-vm: ") else {
            return false;
        };
        if let Some(address) = news.strip_prefix("link ") {
            // An older guest does not say what kind it is.
            let (address, kind) = address.split_once(' ').unwrap_or((address, ""));
            *self = Self {
                address: mac(address),
                carrier: false,
                wired: kind == "wired",
            };
        } else if let Some(carrier) = news.strip_prefix("carrier ") {
            self.carrier = carrier == "1";
        } else if news == "card gone" || news == "started" {
            *self = Self::default();
        }
        *self != before
    }
}

/// `aa:bb:cc:dd:ee:ff`, as Linux writes it. An address for groups, or of zeros, belongs to no card.
fn mac(text: &str) -> Option<[u8; 6]> {
    let mut out = [0; 6];
    let mut parts = text.split(':');
    for byte in &mut out {
        let part = parts.next().filter(|part| {
            part.len() == 2 && part.bytes().all(|digit| digit.is_ascii_hexdigit())
        })?;
        *byte = u8::from_str_radix(part, 16).ok()?;
    }
    (parts.next().is_none() && out[0] & 1 == 0 && out != [0; 6]).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_card() {
        let mut uplink = Uplink::default();
        assert!(!uplink.line("usb 1-1: driver-vm: link 02:00:00:00:00:02"));
        assert!(uplink.line("driver-vm: link 52:54:00:ab:cd:ef"));
        assert_eq!(uplink.address, Some([0x52, 0x54, 0, 0xab, 0xcd, 0xef]));
        assert!(!uplink.carrier);
        assert!(uplink.line("driver-vm: carrier 1") && uplink.carrier);
        assert!(!uplink.line("driver-vm: carrier 1"));
        assert!(uplink.line("driver-vm: carrier 0") && !uplink.carrier);
        assert!(uplink.line("driver-vm: card gone"));
        assert_eq!(uplink, Uplink::default());
    }

    #[test]
    fn knows_a_cable() {
        let mut uplink = Uplink::default();
        for (kind, cable) in [(" wired", true), (" wifi", false), ("", false)] {
            assert!(uplink.line(&format!("driver-vm: link 52:54:00:ab:cd:ef{kind}")));
            assert!(uplink.address.is_some() && !uplink.cable());
            uplink.line("driver-vm: carrier 1");
            assert_eq!(uplink.cable(), cable, "{kind}");
        }
    }

    #[test]
    fn refuses_what_is_no_address() {
        for text in [
            "",
            "52:54:00:ab:cd",
            "52:54:00:ab:cd:ef:01",
            "52:54:00:ab:cd:+f",
            "52:54:00:ab:cd:eff",
            "53:54:00:ab:cd:ef",
            "00:00:00:00:00:00",
        ] {
            assert_eq!(mac(text), None, "{text}");
        }
    }
}
