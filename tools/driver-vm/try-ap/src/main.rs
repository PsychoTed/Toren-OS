// SPDX-License-Identifier: MIT OR Apache-2.0
//! Only for tests: an imitated access point in the guest, next to the real init
//! program. Linux has two simulated radios (`mac80211_hwsim`): `hostapd` runs an access point on
//! `wlan1`, and next to it a second network that hides its name. The init program uses `wlan0` and knows
//! nothing of this.
//!
//! `try-wifi.sh` starts it as `/try-ap`, and it connects the access point to QEMU's test network. In Toren
//! (`make test-driver-vm-wifi`) it is `/init`, and there is nothing behind the access point.

#[path = "../../init/src/frames.rs"]
#[allow(dead_code)] // finding a card
mod frames;

use frames::{Card, attribute, check, forward, open};
use std::ffi::CStr;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::{env, fs, io, mem, ptr, thread, time::Duration};

const AP: &str = "wlan1";
/// The name the card to the test network gets: after `wlan0`, so that the init program, which
/// takes the first card, does not take this one.
const WORLD: &str = "world";

/// The real init program, when this one has its place.
const OURS: &str = "/driver-vm-init";

fn in_toren() -> bool {
    fs::exists(OURS).unwrap_or(false)
}

fn wait_for<T>(mut look: impl FnMut() -> Option<T>) -> T {
    loop {
        if let Some(found) = look() {
            return found;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn named(name: &str) -> Option<Card> {
    Some(Card {
        name: name.to_owned(),
        index: attribute(name, "ifindex")?.parse().ok()?,
        mac: attribute(name, "address")?,
    })
}

fn rename(from: &str, to: &str) -> io::Result<()> {
    // SAFETY: plain data, valid when zero, which outlives the call; both names are shorter
    // than the field and zero-terminated by it.
    unsafe {
        let mut request: libc::ifreq = mem::zeroed();
        for (to, from) in request.ifr_name.iter_mut().zip(from.bytes()) {
            *to = from as libc::c_char;
        }
        for (to, from) in request.ifr_ifru.ifru_newname.iter_mut().zip(to.bytes()) {
            *to = from as libc::c_char;
        }
        let socket = check(libc::socket(libc::AF_PACKET, libc::SOCK_DGRAM, 0))?;
        let result = check(libc::ioctl(
            socket,
            libc::SIOCSIFNAME as _,
            &raw mut request,
        ));
        libc::close(socket);
        result.map(|_| ())
    }
}

/// Linux's own test driver asks for firmware that only Toren has, and for some that nobody has.
fn try_firmware() -> io::Result<()> {
    const ASK: &str = "/sys/devices/virtual/misc/test_firmware/trigger_request";
    // The real init program mounts it.
    wait_for(|| fs::exists(ASK).unwrap_or(false).then_some(()));
    if fs::write(ASK, "toren/none.bin").is_ok() {
        return Err(io::Error::other("got a file that is not there"));
    }
    fs::write(ASK, "toren/try.bin")?;
    // As build-test-guest.sh makes it.
    let wanted: String = (1..=200_000).map(|n| format!("{n}\n")).collect();
    if fs::read("/dev/test_firmware")? != wanted.as_bytes() {
        return Err(io::Error::other("not the right firmware"));
    }
    println!("try-ap: the firmware is right");
    Ok(())
}

fn mount(kind: &CStr, at: &CStr) -> io::Result<()> {
    fs::create_dir_all(at.to_string_lossy().as_ref())?;
    // SAFETY: zero-terminated strings, no data.
    check(unsafe { libc::mount(kind.as_ptr(), at.as_ptr(), kind.as_ptr(), 0, ptr::null()) })?;
    Ok(())
}

/// As the first program: gives the card its name, starts the access point and makes room for
/// the real init program.
fn first() -> io::Result<()> {
    mount(c"sysfs", c"/sys")?;
    if in_toren() {
        // `hostapd` wants random numbers from it.
        mount(c"devtmpfs", c"/dev")?;
        Command::new("/init").arg("serve").spawn()?;
        Command::new("/init").arg("firmware").spawn()?;
        // The init program looks for networks at once, and this one is to be there.
        wait_for(|| (attribute(AP, "operstate")? == "up").then_some(()));
        for at in [c"/dev", c"/sys"] {
            // SAFETY: a zero-terminated string. The access point keeps what it has open.
            check(unsafe { libc::umount2(at.as_ptr(), libc::MNT_DETACH) })?;
        }
        return Err(Command::new(OURS).exec());
    }
    let card = wait_for(|| {
        ["eth0", "eth1"].into_iter().find(|name| {
            fs::read_link(format!("/sys/class/net/{name}/device/driver"))
                .is_ok_and(|driver| driver.ends_with("e1000e"))
        })
    });
    rename(card, WORLD)?;
    // SAFETY: a zero-terminated string.
    check(unsafe { libc::umount(c"/sys".as_ptr()) })?;
    Command::new("/try-ap").arg("serve").spawn()?;
    Err(Command::new("/init").exec())
}

fn access_point() -> io::Result<()> {
    wait_for(|| named(AP));
    // The parameter `ap` on the kernel's command line.
    let kind = match env::var("ap").as_deref() {
        Ok("wpa3") => "wpa_key_mgmt=SAE\nieee80211w=2\n",
        _ => "wpa_key_mgmt=WPA-PSK\n",
    };
    let settings = format!(
        "interface={AP}\ndriver=nl80211\nssid=toren-test\nhw_mode=g\nchannel=1\nwpa=2\n\
         rsn_pairwise=CCMP\nwpa_passphrase=correct horse\n{kind}\
         bss={AP}_1\nssid=toren-hidden\nignore_broadcast_ssid=1\nwpa=2\n\
         rsn_pairwise=CCMP\nwpa_passphrase=correct horse\n{kind}"
    );
    fs::write("/ap.conf", settings)?;
    let mut hostapd = Command::new("/hostapd").arg("/ap.conf").spawn()?;
    if in_toren() {
        return Err(io::Error::other(format!("hostapd: {}", hostapd.wait()?)));
    }
    wait_for(|| (attribute(AP, "operstate")? == "up").then_some(()));
    let sides = [AP, WORLD].map(|name| open(&wait_for(|| named(name)), true));
    let [Ok(ap), Ok(world)] = sides else {
        return Err(io::Error::other("no raw socket"));
    };
    while hostapd.try_wait()?.is_none() {
        let mut waiting = [&ap, &world].map(|socket| libc::pollfd {
            fd: socket.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        // SAFETY: two valid entries.
        check(unsafe { libc::poll(waiting.as_mut_ptr(), 2, 1000) })?;
        forward(&ap, &world)?;
        forward(&world, &ap)?;
    }
    Err(io::Error::other("hostapd ended"))
}

fn main() {
    let result = match env::args().nth(1).as_deref() {
        Some("serve") => access_point(),
        Some("firmware") => try_firmware(),
        _ => first(),
    };
    if let Err(error) = result {
        println!("try-ap: FAIL {error}");
    }
}
