//! The network port of the Raspberry Pi 5: a Cadence controller in RP1, and a chip on the board
//! that drives the cable. This turns on what they need, before `gem-driver` gets the controller:
//! its clocks, the chip's reset pin and the port's address.
//!
//! Register names and places: "RP1 Peripherals", chapters 2 and 3, and the Linux driver `clk-rp1`.

use super::platform;
use super::smp::delay_ms;
use crate::arch::pci::{peek, poke};

/// All of these are offsets in RP1's BAR 1.
const CLOCKS: u64 = 0x1_8000;
/// Per clock: control, whole divider, the source in use.
const PORT_CLOCK: [u64; 3] = [0x64, 0x68, 0x70];
const STAMP_CLOCK: [u64; 3] = [0x134, 0x138, 0x140];
const CLOCK_ON: u32 = 1 << 11;
const CLOCK_SOURCE: u32 = 0x3ff;

const PLL: u64 = 0x2_0000;
const PLL_STATE: u64 = 0x00;
const PLL_LOCKED: u32 = 1 << 31;
const PLL_TIMES: u64 = 0x08;
const PLL_SECOND: u64 = 0x14;
const SECOND_DIVIDER: u32 = 0x1f00;
const SECOND_RESET: u32 = 1 << 16;

/// Pin 32, the fifth of the second bank: its control, the bank's outputs, its electrical setup.
const PIN_CONTROL: u64 = 0xd_4024;
const PIN_FUNCTION: u32 = 0x1f;
const PIN_BY_SOFTWARE: u32 = 5;
const OUTPUTS: u64 = 0xe_4000;
const OUTPUT_ON: u64 = 0x04;
const SET: u64 = 0x2000;
const CLEAR: u64 = 0x3000;
const PIN_SETUP: u64 = 0xf_4014;
const SETUP_NO_OUTPUT: u32 = 1 << 7;
const PIN: u32 = 1 << 4;

/// The controller's registers, and RP1's own for the port behind them.
pub const PORT: u64 = 0x10_0000;
pub const PORT_SIZE: u64 = 0x8000;
const REVISION: u64 = 0xfc;
/// The port's address, low half first.
const ADDRESS: [u64; 2] = [0x88, 0x8c];
const SETUP: u64 = 0x4000;

/// The two registers with an address, if it is one station's.
fn address(mac: [u8; 6]) -> Option<[u32; 2]> {
    (mac != [0; 6] && mac[0] & 1 == 0)
        .then(|| [u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]), u32::from(mac[4]) | u32::from(mac[5]) << 8])
}

/// `base`: RP1's BAR 1. The error is for the boot log.
pub fn init(base: u64) -> Result<(), &'static str> {
    const GONE: &str = "cannot map RP1's registers";
    let show = |what: &str, at: u64, registers: [u64; 6]| {
        if let Some(v) = peek(base + at, registers) {
            crate::println!("RP1: net {what}: {:x} {:x} {:x} {:x} {:x} {:x}", v[0], v[1], v[2], v[3], v[4], v[5]);
        }
    };
    // What the firmware left. A wrong clock or pin shows here and nowhere else.
    show("clocks", CLOCKS, [0x14, 0x64, 0x68, 0x70, 0x134, 0x138]);
    show("pll", PLL, [0x00, 0x04, 0x08, 0x0c, 0x10, 0x14]);
    show("pin", 0, [PIN_CONTROL - 4, PIN_CONTROL, OUTPUTS, OUTPUTS + OUTPUT_ON, OUTPUTS + 8, PIN_SETUP]);
    show("port", PORT, [0x00, 0x04, 0x0c, 0x10, 0x280, 0x294]);
    show("setup", PORT + SETUP, [0x00, 0x04, 0x08, 0x0c, 0x10, 0x14]);

    let [state, times, second] = peek(base + PLL, [PLL_STATE, PLL_TIMES, PLL_SECOND]).ok_or(GONE)?;
    // 20 times the crystal's 50 MHz, and an eighth of that is the port's 125 MHz.
    if state & PLL_LOCKED == 0 || times & 0xfff != 20 {
        return Err("RP1's clock source does not run at 1000 MHz");
    }
    if second & (SECOND_DIVIDER | SECOND_RESET) != 8 << 8 {
        let second = second & !(SECOND_DIVIDER | SECOND_RESET) | 8 << 8;
        poke(base + PLL, PLL_SECOND, second | SECOND_RESET).ok_or(GONE)?;
        delay_ms(1);
        poke(base + PLL, PLL_SECOND, second).ok_or(GONE)?;
        delay_ms(1);
    }
    // Both clocks: their first source (125 MHz; the crystal's 50 MHz for time stamps), undivided.
    for [control, divider, _] in [PORT_CLOCK, STAMP_CLOCK] {
        let [now, by] = peek(base + CLOCKS, [control, divider]).ok_or(GONE)?;
        if now & (CLOCK_ON | CLOCK_SOURCE) != CLOCK_ON || by != 1 {
            let off = now & !(CLOCK_ON | CLOCK_SOURCE);
            poke(base + CLOCKS, control, off).ok_or(GONE)?;
            delay_ms(1);
            poke(base + CLOCKS, divider, 1).ok_or(GONE)?;
            poke(base + CLOCKS, control, off | CLOCK_ON).ok_or(GONE)?;
            delay_ms(1);
        }
    }

    // The chip's reset is low for 5 ms, then the chip needs a while.
    poke(base + OUTPUTS, CLEAR, PIN).ok_or(GONE)?;
    poke(base + OUTPUTS, SET + OUTPUT_ON, PIN).ok_or(GONE)?;
    let [setup, control] = peek(base, [PIN_SETUP, PIN_CONTROL]).ok_or(GONE)?;
    poke(base, PIN_SETUP, setup & !SETUP_NO_OUTPUT).ok_or(GONE)?;
    poke(base, PIN_CONTROL, control & !PIN_FUNCTION | PIN_BY_SOFTWARE).ok_or(GONE)?;
    delay_ms(5);
    poke(base + OUTPUTS, SET, PIN).ok_or(GONE)?;
    delay_ms(50);

    let port = base + PORT;
    let [revision] = peek(port, [REVISION]).ok_or(GONE)?;
    if revision == 0 || revision == u32::MAX {
        return Err("the network controller does not answer");
    }
    // The firmware knows the board's address. Without a device tree that names it, what the
    // firmware wrote to the controller stays, and without both `gem-driver` gives up.
    if let Some(halves) = platform::get().ethernet_mac.and_then(address) {
        for (at, half) in ADDRESS.into_iter().zip(halves) {
            poke(port, at, half).ok_or(GONE)?;
        }
    }
    Ok(())
}

#[cfg(feature = "selftest")]
pub fn test() -> bool {
    address([0x02, 0x11, 0x22, 0x33, 0x44, 0x55]) == Some([0x3322_1102, 0x5544]) && address([0; 6]).is_none() && address([0xff; 6]).is_none()
}
