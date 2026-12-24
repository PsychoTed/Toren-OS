//! Self-test of who memory is for (ADR-0039, section 1).

use super::addrspace::AddressSpace;
use super::frame::{self, Account};
use super::{MapFlags, PAGE_SIZE};

struct Checks(&'static str, bool);

impl Checks {
    fn that(&mut self, what: &str, good: bool) {
        if !good {
            crate::println!("  {}: {what}", self.0);
        }
        self.1 &= good;
    }
}

const BASE: u64 = 0x10_0000_0000;

/// All that a space can have, for a system program and for an ordinary one: it is counted in the space's account,
/// as many pages as the space says that its process pays for, and nothing is left when it is gone. An object
/// counts until the last holder lets go, also when the space that paid for it is gone.
pub fn test_accounts() -> bool {
    const LIMIT: u64 = 1000;
    let mut c = Checks("accounts", true);
    let of = |account| {
        let now = frame::charged();
        match account {
            Account::Kernel => now.kernel,
            Account::Trusted => now.trusted,
            Account::Apps => now.apps,
        }
    };
    c.that("every page is free or in one account", frame::accounts_add_up());
    for (account, other) in [(Account::Trusted, Account::Apps), (Account::Apps, Account::Trusted)] {
        let (before, others) = (of(account), of(other));
        let Ok(space) = AddressSpace::new_for(account) else { return false };
        let mapped = space.map_new(BASE, 5, MapFlags::RW, LIMIT).is_ok()
            && space.map_on_demand(BASE + 5 * PAGE_SIZE, 7, true, LIMIT).is_ok()
            && space.touch(BASE + 6 * PAGE_SIZE, true, false);
        let object = space.create_object(3, LIMIT);
        c.that("made", mapped && object.is_ok());
        let paid = space.charged_pages();
        c.that("what the process pays for", paid == 15 + space.table_pages() && of(account) == before + paid);
        c.that("the other account", of(other) == others);
        c.that("the most that system programs had", account != Account::Trusted || frame::charged().trusted_peak >= before + paid);
        drop(space);
        c.that("the object is left", of(account) == before + 3);
        drop(object);
        c.that("nothing is left", of(account) == before && of(other) == others);
    }
    c.1
}

/// An ordinary program takes all the memory it can get, page by page at the end. The system's programs can still have
/// their whole reserve, and the kernel its own, while no ordinary program gets a page. Then it all comes back.
pub fn test_reserve() -> bool {
    let mut c = Checks("reserve", true);
    let reserve = super::reserve();
    let total = frame::stats().0;
    let (free, before) = (frame::available(Account::Apps), frame::charged());
    let (Ok(app), Ok(other), Ok(system)) = (AddressSpace::new(), AddressSpace::new(), AddressSpace::new_for(Account::Trusted)) else { return false };
    let (mut at, mut size) = (BASE, 1 << 18);
    while size > 0 {
        match app.map_on_demand(at, size, true, total) {
            Ok(()) => at += size * PAGE_SIZE,
            Err(_) => size /= 2,
        }
    }
    let got = (at - BASE) / PAGE_SIZE;
    // A page that needs a new table needs two, so up to three can be left (DOS-274). An object needs no table.
    let rest = app.create_object(frame::available(Account::Apps), total);
    c.that("more than the old limit of 64 MiB", got > 16 * 1024);
    // The rest went to the three spaces and their tables.
    c.that("all there was", frame::available(Account::Apps) < 4 && got + app.table_pages() + 16 > free);
    c.that("nothing for another program", other.map_new(BASE, 1, MapFlags::RW, total).is_err() && other.create_object(1, total).is_err());
    let left = reserve.trusted - frame::charged().trusted;
    // One page in 512 is a table.
    let pages = left - left / 512 - 8;
    c.that("the reserve for the system's programs", system.map_on_demand(BASE, pages, true, total).is_ok());
    c.that("the kernel's", frame::available(Account::Kernel) >= reserve.kernel);
    c.that("still nothing for another program", other.map_on_demand(BASE, 1, true, total).is_err());
    c.that("what was promised is there", app.touch(BASE, true, false) && app.touch(at - PAGE_SIZE, true, false));
    drop((rest, app, other, system));
    c.that("it came back", frame::charged().apps == before.apps && frame::charged().trusted == before.trusted);
    c.1
}

/// Calls for more pages than one step has: they do the same as for a few, and one that fails in a later step takes
/// back what the first ones did.
pub fn test_steps() -> bool {
    use super::addrspace::MapNewError;
    use super::memobj::Part;
    use crate::arch::paging::Access;
    // Two whole steps and a part of one.
    const PAGES: u64 = 2 * 4096 + 5;
    const LIMIT: u64 = 4 * PAGES;
    let last = BASE + (PAGES - 1) * PAGE_SIZE;
    let far = BASE + (1 << 40);
    let mut c = Checks("steps", true);
    let before = frame::charged();
    let Ok(space) = AddressSpace::new() else { return false };

    c.that("one page in the way", space.map_new(last, 1, MapFlags::RW, LIMIT).is_ok());
    c.that("new", matches!(space.map_new(BASE, PAGES, MapFlags::RW, LIMIT), Err(MapNewError::Map(_))) && space.pages() == 1);
    c.that("on demand", matches!(space.map_on_demand(BASE, PAGES, true, LIMIT), Err(MapNewError::Map(_))) && space.pages() == 1);
    let promised = frame::promised();
    let Ok(object) = space.create_object(PAGES, LIMIT) else { return false };
    let whole = Part { first: 0, pages: PAGES };
    c.that("object", space.map_object(&object, whole, BASE, true, LIMIT, &|| true).is_err() && space.translate(BASE).is_none());
    c.that("access", space.protect(BASE, PAGES, Access::Read).is_err() && space.unmap_range(BASE, PAGES) == 1);

    // `alive` is asked once, and a no takes it all back.
    let asked = core::cell::Cell::new(0);
    let revoked = || {
        asked.set(asked.get() + 1);
        false
    };
    c.that("revoked", space.map_object(&object, whole, BASE, true, LIMIT, &revoked).is_err() && asked.get() == 1);
    c.that("nothing of it", space.translate(BASE).is_none() && space.translate(last).is_none());
    c.that("an object", space.map_object(&object, whole, BASE, true, LIMIT, &|| true) == Ok(PAGES));
    c.that("the last page is the last", space.translate(last).is_some_and(|(phys, _)| phys == object.frame(PAGES - 1)));
    // Far more than there is, and most of it empty.
    c.that("unmapped", space.map_new(far, 1, MapFlags::RW, LIMIT).is_ok() && space.unmap_range(BASE, 1 << 30) == PAGES + 1);
    drop(object);

    c.that("mapped", space.map_new(BASE, PAGES, MapFlags::RW, LIMIT).is_ok() && space.pages() == PAGES);
    c.that("written", space.copy_to_user(last, b"end").is_ok());
    c.that("closed", space.protect(BASE, PAGES, Access::Read).is_ok() && space.copy_to_user(last, b"no").is_err());
    c.that("opened", space.protect(BASE, PAGES, Access::ReadWrite).is_ok() && space.copy_to_user(last, b"yes").is_ok());
    c.that("read only", space.make_read_only(BASE, PAGES) && space.protect(BASE, PAGES, Access::ReadWrite).is_err());
    c.that("the quota", matches!(space.map_new(far, LIMIT, MapFlags::RW, LIMIT), Err(MapNewError::Quota)));
    c.that("a size that nothing has", matches!(space.map_new(far, 1 << 33, MapFlags::RW, u64::MAX), Err(MapNewError::NoMemory)));
    drop(space);
    c.that("all came back", frame::promised() == promised && frame::charged().apps == before.apps);
    c.1
}
