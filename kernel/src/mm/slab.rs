//! Slab-cachar för små allokeringar (16–1024 byte).
//!
//! Varje storleksklass har egna sidor ("slabs") om 4 KiB som delas i lika
//! stora objekt. Det ger snabb allokering (ingen sökning), ingen
//! fragmentering mellan storlekar, och objekt av samma storlek hamnar
//! tillsammans. Större allokeringar går till den vanliga heapen.
//!
//! Slab-sidorna lånas från heapen, så de ligger i heapens slumpade del av
//! adressrymden med skyddssida, precis som allt annat på heapen. En slab som
//! blir helt tom lämnas tillbaka, utom en per klass som sparas för att inte
//! växla fram och tillbaka.
//!
//! Säkerhet: ett objekt nollställs när det frigörs (samma regel som heapen),
//! så ingen gammal data följer med till nästa ägare.
//!
//! En enda uppsättning cachar för hela systemet. Per CPU kommer med SMP.
//!
//! Layout i en slab: huvud (`Header`) först, sedan objekten. Huvudet hittas
//! från en objektadress genom att runda ned till sidgränsen.

use super::PAGE_SIZE;
use core::ptr::null_mut;

pub const CLASSES: [usize; 7] = [16, 32, 64, 128, 256, 512, 1024];
const SLAB_SIZE: usize = PAGE_SIZE as usize;

/// Storleksklass för en allokering, eller `None` om den ska till heapen.
pub fn class_for(size: usize, align: usize) -> Option<usize> {
    if align > SLAB_SIZE {
        return None;
    }
    // Objekten ligger på multiplar av klassens storlek från sidans början,
    // så klassen ger också justeringen.
    CLASSES.iter().position(|&c| c >= size.max(align))
}

#[repr(C)]
struct Header {
    /// Länkar i klassens lista över slabs med lediga objekt.
    next: *mut Header,
    prev: *mut Header,
    /// Första lediga objektet (enkellänkad lista genom objekten själva).
    free: *mut Free,
    in_use: u16,
    capacity: u16,
    class: u8,
    /// Sant om slabben ligger i listan `partial`.
    listed: bool,
}

#[repr(C)]
struct Free {
    next: *mut Free,
}

/// Första objektets avstånd från sidans början: huvudet avrundat uppåt till
/// klassens storlek, så att varje objekt blir justerat till sin storlek.
fn first_offset(size: usize) -> usize {
    core::mem::size_of::<Header>().div_ceil(size) * size
}

#[derive(Clone, Copy)]
pub struct ClassStats {
    pub size: usize,
    pub slabs: u64,
    pub in_use: u64,
    pub capacity: u64,
}

pub struct Cache {
    partial: [*mut Header; CLASSES.len()],
    /// En helt tom slab per klass som sparas i stället för att lämnas tillbaka.
    spare: [*mut Header; CLASSES.len()],
    slabs: [u64; CLASSES.len()],
    in_use: [u64; CLASSES.len()],
}

unsafe impl Send for Cache {}

impl Cache {
    pub const fn new() -> Cache {
        Cache {
            partial: [null_mut(); CLASSES.len()],
            spare: [null_mut(); CLASSES.len()],
            slabs: [0; CLASSES.len()],
            in_use: [0; CLASSES.len()],
        }
    }

    /// Lägg till en ny slab i klassen.
    ///
    /// # Safety
    /// `page` måste vara 4 KiB, sidjusterad, oanvänd och bara ägas av cachen.
    pub unsafe fn add_slab(&mut self, class: usize, page: *mut u8) {
        unsafe {
            core::ptr::write_bytes(page, 0, SLAB_SIZE);
            let h = init_slab(page, class);
            self.slabs[class] += 1;
            self.push(class, h);
        }
    }

    /// Allokera ett nollställt objekt. `None` betyder att klassen behöver en
    /// ny slab (`add_slab`).
    pub fn alloc(&mut self, class: usize) -> Option<*mut u8> {
        let mut h = self.partial[class];
        if h.is_null() {
            h = core::mem::replace(&mut self.spare[class], null_mut());
            if h.is_null() {
                return None;
            }
            self.push(class, h);
        }
        // SAFETY: h är en slab i listan, alltså med minst ett ledigt objekt.
        unsafe {
            let obj = (*h).free;
            (*h).free = (*obj).next;
            (*obj).next = null_mut(); // objektet ska lämnas ut nollställt
            (*h).in_use += 1;
            if (*h).free.is_null() {
                self.unlink(class, h);
            }
            self.in_use[class] += 1;
            Some(obj as *mut u8)
        }
    }

    /// Frigör ett objekt. Returnerar en sida som ska lämnas tillbaka till
    /// heapen, om slabben blev tom och det redan finns en reserv.
    ///
    /// # Safety
    /// `ptr` måste komma från `alloc` med samma klass och inte redan vara frigjord.
    pub unsafe fn free(&mut self, class: usize, ptr: *mut u8) -> Option<*mut u8> {
        let size = CLASSES[class];
        unsafe {
            core::ptr::write_bytes(ptr, 0, size);
            let h = (ptr as usize & !(SLAB_SIZE - 1)) as *mut Header;
            debug_assert_eq!((*h).class as usize, class);
            let obj = ptr as *mut Free;
            (*obj).next = (*h).free;
            (*h).free = obj;
            (*h).in_use -= 1;
            self.in_use[class] -= 1;
            if !(*h).listed {
                self.push(class, h);
            }
            if (*h).in_use > 0 {
                return None;
            }
            self.unlink(class, h);
            if self.spare[class].is_null() {
                self.spare[class] = h;
                return None;
            }
            self.slabs[class] -= 1;
            // Lämnas tillbaka: nollställ huvudet också.
            core::ptr::write_bytes(h as *mut u8, 0, first_offset(size));
            Some(h as *mut u8)
        }
    }

    fn push(&mut self, class: usize, h: *mut Header) {
        unsafe {
            (*h).prev = null_mut();
            (*h).next = self.partial[class];
            if !self.partial[class].is_null() {
                (*self.partial[class]).prev = h;
            }
            (*h).listed = true;
        }
        self.partial[class] = h;
    }

    fn unlink(&mut self, class: usize, h: *mut Header) {
        unsafe {
            if !(*h).listed {
                return;
            }
            if (*h).prev.is_null() {
                self.partial[class] = (*h).next;
            } else {
                (*(*h).prev).next = (*h).next;
            }
            if !(*h).next.is_null() {
                (*(*h).next).prev = (*h).prev;
            }
            (*h).next = null_mut();
            (*h).prev = null_mut();
            (*h).listed = false;
        }
    }

    pub fn stats(&self) -> [ClassStats; CLASSES.len()] {
        core::array::from_fn(|i| {
            let per = ((SLAB_SIZE - first_offset(CLASSES[i])) / CLASSES[i]) as u64;
            ClassStats { size: CLASSES[i], slabs: self.slabs[i], in_use: self.in_use[i], capacity: self.slabs[i] * per }
        })
    }
}

/// Bygg en ny slab i en nollställd sida: huvud + lista över alla objekt.
unsafe fn init_slab(page: *mut u8, class: usize) -> *mut Header {
    let size = CLASSES[class];
    let first = first_offset(size);
    let capacity = (SLAB_SIZE - first) / size;
    let h = page as *mut Header;
    unsafe {
        let mut free: *mut Free = null_mut();
        // Bakifrån, så att listan börjar med lägsta adressen.
        for i in (0..capacity).rev() {
            let obj = page.add(first + i * size) as *mut Free;
            (*obj).next = free;
            free = obj;
        }
        h.write(Header { next: null_mut(), prev: null_mut(), free, in_use: 0, capacity: capacity as u16, class: class as u8, listed: false });
    }
    h
}
