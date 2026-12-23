//! Self-test of who memory is for (ADR-0039, section 1).

use super::addrspace::AddressSpace;
use super::frame::{self, Account};
use super::{MapFlags, PAGE_SIZE};

/// All that a space can have, for a system program and for an ordinary one: it is counted in the space's account,
/// as many pages as the space says that its process pays for, and nothing is left when it is gone. An object
/// counts until the last holder lets go, also when the space that paid for it is gone.
pub fn test_accounts() -> bool {
    const BASE: u64 = 0x4000_0000;
    const LIMIT: u64 = 1000;
    let mut ok = true;
    let mut check = |what: &str, good: bool| {
        if !good {
            crate::println!("  accounts: {what}");
        }
        ok &= good;
    };
    let of = |account| {
        let now = frame::charged();
        match account {
            Account::Kernel => now.kernel,
            Account::Trusted => now.trusted,
            Account::Apps => now.apps,
        }
    };
    check("every page is free or in one account", frame::accounts_add_up());
    for (account, other) in [(Account::Trusted, Account::Apps), (Account::Apps, Account::Trusted)] {
        let (before, others) = (of(account), of(other));
        let Ok(space) = AddressSpace::new_for(account) else { return false };
        let mapped = space.map_new(BASE, 5, MapFlags::RW, LIMIT).is_ok()
            && space.map_on_demand(BASE + 5 * PAGE_SIZE, 7, true, LIMIT).is_ok()
            && space.touch(BASE + 6 * PAGE_SIZE, true, false);
        let object = space.create_object(3, LIMIT);
        check("made", mapped && object.is_ok());
        let paid = space.charged_pages();
        check("what the process pays for", paid == 15 + space.table_pages() && of(account) == before + paid);
        check("the other account", of(other) == others);
        check("the most that system programs had", account != Account::Trusted || frame::charged().trusted_peak >= before + paid);
        drop(space);
        check("the object is left", of(account) == before + 3);
        drop(object);
        check("nothing is left", of(account) == before && of(other) == others);
    }
    ok
}
